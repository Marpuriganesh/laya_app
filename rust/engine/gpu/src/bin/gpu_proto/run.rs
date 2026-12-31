//! Runs one stroke on the CPU core (the app's path, `paint_to_stack`) and on the GPU (the core's dab
//! list, then the GPU). Both paths time every input event and the whole stroke.

use std::time::Instant;

use sketch_core::{BrushConfig, CanvasView, CompositeStack, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{check_supported, gpu_dab_from_record, stroke_texture_offset, texture_mask_lut, DirtyRect, GpuBrushRenderer, GpuDab, StrokeSettings, StrokeTexture};

use crate::recording::StrokeInput;

/// Timings for one event on either path, in milliseconds.
#[derive(Debug, Clone, Copy, Default)]
pub struct EventTiming {
    /// CPU time to produce the event's dabs (GPU path) or to paint and recomposite (CPU path).
    pub cpu_ms: f64,
    /// Submit + wait-until-done on the GPU (GPU path only).
    pub gpu_ms: f64,
}

/// One whole stroke on one path.
pub struct StrokeRun {
    pub events: Vec<EventTiming>,
    /// Union of the GPU dirty rectangles (GPU path only).
    pub dirty: Option<DirtyRect>,
    /// Begin through finish, including per-stroke setup.
    pub total_ms: f64,
    pub dab_count: usize,
}

/// Paints the stroke on the CPU core, with the app's recomposite. Returns the run and the display pixels.
pub fn run_cpu(stroke: &StrokeInput, width: u32, height: u32) -> (StrokeRun, Vec<u8>) {
    let mut stack = CompositeStack::with_background(width, height, [255, 255, 255, 255], true);
    let mut engine = PixelBrushEngine::new(stroke.config.clone());
    engine.set_stroke_seed(stroke.seed);
    engine.set_canvas_px_per_point(stroke.canvas_px_per_point);
    engine.enable_dab_log();
    let total = Instant::now();
    let mut events = Vec::with_capacity(stroke.events.len());
    for (index, event) in stroke.events.iter().enumerate() {
        let start = Instant::now();
        if index == 0 {
            engine.begin_stroke_on_stack(*event, &mut stack);
        } else {
            engine.paint_to_stack(*event, &mut stack);
        }
        events.push(EventTiming { cpu_ms: ms(start), gpu_ms: 0.0 });
    }
    engine.finish_stroke_on_stack(&mut stack);
    engine.end_stroke();
    let total_ms = ms(total);
    let dab_count = engine.take_dab_log().len();
    (StrokeRun { events, dirty: None, total_ms, dab_count }, stack.get_display_pixels().to_vec())
}

/// Paints the stroke with the core's dab list and the GPU. `renderer` must be reset by the caller.
/// Returns the run and, when `readback` is set, the display pixels.
pub fn run_gpu(stroke: &StrokeInput, renderer: &mut GpuBrushRenderer, readback: bool) -> Result<(StrokeRun, Option<Vec<u8>>), String> {
    check_supported(&stroke.config)?;
    let texture_data = stroke.config.texture.as_ref().map(|texture| (texture, texture_mask_lut(texture), stroke_texture_offset(texture, stroke.seed)));
    let texture = texture_data.as_ref().map(|(texture, lut, offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset: *offset, scale: texture.scale, lut: *lut });
    let settings = StrokeSettings { opacity: stroke.config.opacity, color: stroke.config.color, texture };
    let mut engine = PixelBrushEngine::new(stroke.config.clone());
    engine.set_stroke_seed(stroke.seed);
    engine.set_canvas_px_per_point(stroke.canvas_px_per_point);
    engine.enable_dab_log();
    // The engine paints into a zero-size surface: every dab is logged before the blit, which then clips to nothing.
    let mut scratch = CanvasView::new(0, 0);
    let total = Instant::now();
    renderer.begin_stroke(&settings);
    let mut events = Vec::with_capacity(stroke.events.len());
    let mut dab_count = 0;
    let mut dirty = None;
    for (index, event) in stroke.events.iter().enumerate() {
        let start = Instant::now();
        let gpu_dabs = generate(&mut engine, &mut scratch, *event, index == 0, &stroke.config, &mut dab_count);
        let cpu_ms = ms(start);
        let start = Instant::now();
        dirty = union(dirty, renderer.paint_dabs(&gpu_dabs));
        events.push(EventTiming { cpu_ms, gpu_ms: ms(start) });
    }
    let finish_dabs = finish(&mut engine, &mut scratch, &stroke.config, &mut dab_count);
    dirty = union(dirty, renderer.paint_dabs(&finish_dabs));
    engine.end_stroke();
    let total_ms = ms(total);
    let pixels = readback.then(|| renderer.read_display());
    Ok((StrokeRun { events, dirty, total_ms, dab_count }, pixels))
}

/// One engine call (begin or paint) and its logged dabs as GPU instances.
fn generate(engine: &mut PixelBrushEngine, scratch: &mut CanvasView, event: StrokeEvent, is_begin: bool, config: &BrushConfig, dab_count: &mut usize) -> Vec<GpuDab> {
    if is_begin {
        engine.begin_stroke(event, scratch);
    } else {
        engine.paint_to(event, scratch);
    }
    collect(engine, config, dab_count)
}

fn finish(engine: &mut PixelBrushEngine, scratch: &mut CanvasView, config: &BrushConfig, dab_count: &mut usize) -> Vec<GpuDab> {
    engine.finish_stroke(scratch);
    collect(engine, config, dab_count)
}

fn collect(engine: &mut PixelBrushEngine, config: &BrushConfig, dab_count: &mut usize) -> Vec<GpuDab> {
    let records = engine.take_dab_log();
    *dab_count += records.len();
    records.iter().filter_map(|record| gpu_dab_from_record(record, config)).collect()
}

/// Smallest rectangle holding both (either may be empty).
pub fn union(a: Option<DirtyRect>, b: Option<DirtyRect>) -> Option<DirtyRect> {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some(a), Some(b)) => {
            let x0 = a.x.min(b.x);
            let y0 = a.y.min(b.y);
            let x1 = (a.x + a.w).max(b.x + b.w);
            let y1 = (a.y + a.h).max(b.y + b.h);
            Some(DirtyRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
        }
    }
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}
