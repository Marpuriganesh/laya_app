//! Runs one stroke on the CPU core (the app's path, `paint_to_stack`) and on the GPU (the core's dab
//! list, then the GPU). Input is either one step per event (the app today) or one step per 8 ms frame
//! of stroke time (several events per CPU paint and per GPU submit). Every step is timed, and so is the whole stroke.

use std::ops::Range;
use std::time::Instant;

use sketch_core::brush::rect::Rect;
use sketch_core::{BrushConfig, CanvasView, CompositeStack, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{check_supported, gpu_dab_from_record, stroke_texture_offset, texture_mask_lut, DirtyRect, GpuBrushRenderer, GpuDab, StrokeSettings, StrokeTexture};

use crate::recording::StrokeInput;

/// One display frame at 120 Hz. Events whose stroke times fall in the same frame form one batch.
const FRAME_SECONDS: f64 = 0.008;

/// How input events are grouped into steps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Batching {
    /// One step per input event, as `brush_commands.rs` does today.
    PerEvent,
    /// One step per 8 ms frame of stroke time: all of its events are painted, then submitted once.
    Frame,
}

/// Timings for one step on either path, in milliseconds.
#[derive(Debug, Clone, Copy, Default)]
pub struct StepTiming {
    /// CPU time to produce the step's dabs (GPU path) or to paint and recomposite (CPU path).
    pub cpu_ms: f64,
    /// Submit + wait-until-done on the GPU (GPU path only).
    pub gpu_ms: f64,
}

/// One whole stroke on one path.
pub struct StrokeRun {
    pub steps: Vec<StepTiming>,
    /// Union of the GPU dirty rectangles (GPU path only).
    pub dirty: Option<DirtyRect>,
    /// Begin through finish, including per-stroke setup.
    pub total_ms: f64,
    pub dab_count: usize,
}

/// Index ranges of the input events, one range per step. Frames split where the 8 ms bucket of the stroke time changes.
pub fn steps(stroke: &StrokeInput, batching: Batching) -> Vec<Range<usize>> {
    let events = &stroke.events;
    match batching {
        Batching::PerEvent => (0..events.len()).map(|index| index..index + 1).collect(),
        Batching::Frame => {
            let mut ranges = Vec::new();
            let mut start = 0;
            for index in 1..events.len() {
                if frame_index(events[index].time) != frame_index(events[start].time) {
                    ranges.push(start..index);
                    start = index;
                }
            }
            if !events.is_empty() {
                ranges.push(start..events.len());
            }
            ranges
        }
    }
}

/// The 8 ms frame a stroke time falls in.
fn frame_index(time_seconds: f32) -> i64 {
    (time_seconds as f64 / FRAME_SECONDS).floor() as i64
}

/// Paints the stroke on the CPU core, with the app's recomposite. Returns the run and the display pixels.
/// `PerEvent` calls `paint_to_stack` like the app. `Frame` paints each frame's events into the layer, then recomposites once.
pub fn run_cpu(stroke: &StrokeInput, width: u32, height: u32, batching: Batching) -> (StrokeRun, Vec<u8>) {
    let mut stack = CompositeStack::with_background(width, height, [255, 255, 255, 255], true);
    let mut engine = PixelBrushEngine::new(stroke.config.clone());
    engine.set_stroke_seed(stroke.seed);
    engine.set_canvas_px_per_point(stroke.canvas_px_per_point);
    engine.enable_dab_log();
    let total = Instant::now();
    let mut timings = Vec::new();
    for range in steps(stroke, batching) {
        let start = Instant::now();
        match batching {
            Batching::PerEvent => {
                let event = stroke.events[range.start];
                if range.start == 0 {
                    engine.begin_stroke_on_stack(event, &mut stack);
                } else {
                    engine.paint_to_stack(event, &mut stack);
                }
            }
            Batching::Frame => {
                if let Some(dirty) = paint_frame_cpu(&mut engine, &mut stack, &stroke.events[range.clone()], range.start == 0) {
                    stack.composite_rect(&dirty);
                }
            }
        }
        timings.push(StepTiming { cpu_ms: ms(start), gpu_ms: 0.0 });
    }
    engine.finish_stroke_on_stack(&mut stack);
    engine.end_stroke();
    let total_ms = ms(total);
    let dab_count = engine.take_dab_log().len();
    (StrokeRun { steps: timings, dirty: None, total_ms, dab_count }, stack.get_display_pixels().to_vec())
}

/// Paints one frame's events into the active layer buffer, without recompositing. Mirrors `begin_stroke_on_stack` and
/// `paint_to_stack` for a plain visible raster layer. Returns the frame's dirty rect.
fn paint_frame_cpu(engine: &mut PixelBrushEngine, stack: &mut CompositeStack, events: &[StrokeEvent], begin: bool) -> Option<Rect> {
    let layer = stack.active_layer_mut()?;
    engine.alpha_locked = layer.alpha_locked;
    let buffer = &mut layer.buffer;
    let (begin_dirty, rest) = if begin { (engine.begin_stroke(events[0], buffer), &events[1..]) } else { (None, events) };
    union_rect(begin_dirty, engine.paint_coalesced_events(rest, buffer))
}

/// Paints the stroke with the core's dab list and the GPU. `renderer` must be reset by the caller.
/// `geometry_only` makes the core skip mask and texture work (the dab list is identical). Returns the run and,
/// when `readback` is set, the display pixels.
pub fn run_gpu(stroke: &StrokeInput, renderer: &mut GpuBrushRenderer, readback: bool, batching: Batching, geometry_only: bool) -> Result<(StrokeRun, Option<Vec<u8>>), String> {
    check_supported(&stroke.config)?;
    let texture_data = stroke.config.texture.as_ref().map(|texture| (texture, texture_mask_lut(texture), stroke_texture_offset(texture, stroke.seed)));
    let texture = texture_data.as_ref().map(|(texture, lut, offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset: *offset, scale: texture.scale, mode: texture.mode, soft: texture.use_soft_texturing, lut: *lut });
    let settings = StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: stroke.config.opacity, color: stroke.config.color, texture, image_tip: None };
    let mut engine = PixelBrushEngine::new(stroke.config.clone());
    engine.set_stroke_seed(stroke.seed);
    engine.set_canvas_px_per_point(stroke.canvas_px_per_point);
    engine.set_geometry_only(geometry_only);
    engine.enable_dab_log();
    // The engine paints into a zero-size surface: every dab is logged before the blit, which then clips to nothing.
    let mut scratch = CanvasView::new(0, 0);
    let total = Instant::now();
    renderer.begin_stroke(&settings).expect("begin stroke");
    let mut timings = Vec::new();
    let mut dab_count = 0;
    let mut dirty = None;
    for range in steps(stroke, batching) {
        let start = Instant::now();
        let mut gpu_dabs = Vec::new();
        for index in range {
            generate(&mut engine, &mut scratch, stroke.events[index], index == 0, &stroke.config, &mut dab_count, &mut gpu_dabs);
        }
        let cpu_ms = ms(start);
        let start = Instant::now();
        dirty = union(dirty, renderer.paint_dabs(&gpu_dabs));
        timings.push(StepTiming { cpu_ms, gpu_ms: ms(start) });
    }
    let mut finish_dabs = Vec::new();
    finish(&mut engine, &mut scratch, &stroke.config, &mut dab_count, &mut finish_dabs);
    dirty = union(dirty, renderer.paint_dabs(&finish_dabs));
    engine.end_stroke();
    let total_ms = ms(total);
    let pixels = readback.then(|| renderer.read_display());
    Ok((StrokeRun { steps: timings, dirty, total_ms, dab_count }, pixels))
}

/// One engine call (begin or paint). Its logged dabs are appended to `out` as GPU instances.
fn generate(engine: &mut PixelBrushEngine, scratch: &mut CanvasView, event: StrokeEvent, is_begin: bool, config: &BrushConfig, dab_count: &mut usize, out: &mut Vec<GpuDab>) {
    if is_begin {
        engine.begin_stroke(event, scratch);
    } else {
        engine.paint_to(event, scratch);
    }
    collect(engine, config, dab_count, out);
}

fn finish(engine: &mut PixelBrushEngine, scratch: &mut CanvasView, config: &BrushConfig, dab_count: &mut usize, out: &mut Vec<GpuDab>) {
    engine.finish_stroke(scratch);
    collect(engine, config, dab_count, out);
}

fn collect(engine: &mut PixelBrushEngine, config: &BrushConfig, dab_count: &mut usize, out: &mut Vec<GpuDab>) {
    let records = engine.take_dab_log();
    *dab_count += records.len();
    out.extend(records.iter().filter_map(|record| gpu_dab_from_record(record, config)));
}

/// Smallest rectangle holding both (either may be empty).
fn union_rect(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some(a), Some(b)) => Some(a.expand_to_include(Some(&b))),
    }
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
