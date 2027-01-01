//! Replays one recording the way the app's GPU path does, on a presenter's device: the app's four renderer builds at
//! start, then per 8 ms frame of stroke time: queue the frame's dabs, `flush_frame`, copy the changed rect to the
//! presenter's canvas. Stroke end drains, reads the dirty rect back and checks the presenter's health. Validation and
//! out-of-memory error scopes wrap each stroke, and the presenter's device-lost handler prints the last submission.
//!
//! Gaps against the real app: no window surface (the presenter is offscreen, so Fifo pacing and the swapchain are not
//! exercised), no release tail, no CPU layer and no thumbnail IPC. Events are batched by their recorded times, not
//! slept for.
//!
//! Run: `cargo run --release -p sketch_gpu --example app_path_replay -- <recording-folder> [strokes-to-repeat]`

#[path = "../src/bin/gpu_proto/recording.rs"]
mod recording;

use std::path::PathBuf;
use std::time::Instant;

use sketch_core::{CanvasView, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{check_supported, gpu_dab_from_record, stroke_texture_offset, texture_mask_lut, CanvasPresenter, DirtyRect, GpuBrushRenderer, GpuDab, StrokeSettings, StrokeTexture, ViewUniform};

use recording::StrokeInput;

/// Same frame size as the app's flush batching (120 Hz).
const FRAME_SECONDS: f64 = 0.008;
/// Renderer builds at start: the app logs "renderer ready" four times.
const STARTUP_RENDERERS: usize = 4;
/// The app's canvas size for this document.
const SURFACE: [u32; 2] = [2880, 1800];

fn frame_index(time_seconds: f32) -> i64 {
    (time_seconds as f64 / FRAME_SECONDS).floor() as i64
}

/// Event index ranges that share one 8 ms frame of stroke time.
fn frames(events: &[StrokeEvent]) -> Vec<std::ops::Range<usize>> {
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

fn union(a: Option<DirtyRect>, b: Option<DirtyRect>) -> Option<DirtyRect> {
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

/// Engine output for one call, as GPU instances. Same path as the app's `queue_logged_dabs`.
fn collect(engine: &mut PixelBrushEngine, config: &sketch_core::BrushConfig, out: &mut Vec<GpuDab>) -> usize {
    let records = engine.take_dab_log();
    out.extend(records.iter().filter_map(|record| gpu_dab_from_record(record, config)));
    records.len()
}

/// One stroke on the renderer. Returns the canvas rect it touched and the largest dab count in one flush.
fn replay_stroke(renderer: &mut GpuBrushRenderer, presenter: &mut CanvasPresenter, stroke: &StrokeInput, width: u32, height: u32) -> Result<(Option<DirtyRect>, usize), String> {
    check_supported(&stroke.config)?;
    let texture_data = stroke.config.texture.as_ref().map(|texture| (texture, texture_mask_lut(texture), stroke_texture_offset(texture, stroke.seed)));
    let texture = texture_data.as_ref().map(|(texture, lut, offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset: *offset, scale: texture.scale, mode: texture.mode, soft: texture.use_soft_texturing, lut: *lut });
    let settings = StrokeSettings { alpha_locked: false, painting: stroke.config.painting_mode, erase: sketch_gpu::erases(&stroke.config), blend_mode: stroke.config.blend_mode, opacity: stroke.config.opacity, color: stroke.config.color, texture, image_tip: None };
    let mut engine = PixelBrushEngine::new(stroke.config.clone());
    engine.set_stroke_seed(stroke.seed);
    engine.set_canvas_px_per_point(stroke.canvas_px_per_point);
    engine.set_geometry_only(true);
    engine.enable_dab_log();
    let mut scratch = CanvasView::new(0, 0);
    let device = renderer.device().clone();
    let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let memory_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    renderer.begin_stroke(&settings)?;
    let mut dirty = None;
    let mut largest = 0;
    for (frame_number, range) in frames(&stroke.events).into_iter().enumerate() {
        let mut gpu_dabs = Vec::new();
        for index in range {
            let event = stroke.events[index];
            if index == 0 {
                engine.begin_stroke(event, &mut scratch);
            } else {
                engine.paint_to(event, &mut scratch);
            }
            collect(&mut engine, &stroke.config, &mut gpu_dabs);
        }
        largest = largest.max(gpu_dabs.len());
        renderer.queue_dabs(&gpu_dabs);
        let flushed = renderer.flush_frame();
        dirty = union(dirty, flushed);
        if let Some(rect) = flushed {
            presenter.ensure_canvas_size(width, height);
            presenter.copy_rect_from(renderer.display_texture(), [rect.x, rect.y, rect.w, rect.h])?;
        }
        presenter.check_healthy().map_err(|error| format!("frame {frame_number}: {error}"))?;
    }
    let mut finish = Vec::new();
    engine.finish_stroke(&mut scratch);
    collect(&mut engine, &stroke.config, &mut finish);
    engine.end_stroke();
    renderer.queue_dabs(&finish);
    dirty = union(dirty, renderer.drain());
    if let Some(rect) = dirty {
        let readback = renderer.start_layer_readback_rect(rect);
        let mut readback = readback;
        loop {
            if let Some(result) = readback.try_take(&device) {
                result?;
                break;
            }
        }
    }
    let out_of_memory = pollster::block_on(memory_scope.pop());
    let validation = pollster::block_on(validation_scope.pop());
    if let Some(error) = validation.or(out_of_memory) {
        return Err(format!("wgpu error scope: {error:?}"));
    }
    presenter.check_healthy()?;
    Ok((dirty, largest))
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(args.next().ok_or("usage: app_path_replay <recording-folder> [repeats]")?);
    let repeats: usize = args.next().map(|value| value.parse().map_err(|error| format!("repeats: {error}"))).transpose()?.unwrap_or(1);
    let take = recording::load_take(&folder)?;
    let (width, height) = (take.width, take.height);
    let mut presenter = CanvasPresenter::new_offscreen()?;
    let (device, queue) = presenter.shared_device();
    println!("presenter: offscreen, display {}x{}", SURFACE[0], SURFACE[1]);
    // The app builds a renderer when the canvas is set (warm_up) and each time it is replaced. Startup does four.
    let mut renderer = None;
    for index in 0..STARTUP_RENDERERS {
        let started = Instant::now();
        renderer = Some(GpuBrushRenderer::new(device.clone(), queue.clone(), width, height));
        println!("renderer build {} in {:.1} ms", index + 1, started.elapsed().as_secs_f64() * 1000.0);
    }
    let mut renderer = renderer.expect("at least one build");
    let _ = presenter.draw_to_texture(SURFACE[0], SURFACE[1], &ViewUniform::new([0.0, 0.0], [SURFACE[0] as f32, SURFACE[1] as f32], 0.0))?;
    for repeat in 0..repeats {
        for (index, stroke) in take.strokes.iter().enumerate() {
            let started = Instant::now();
            match replay_stroke(&mut renderer, &mut presenter, stroke, width, height) {
                Ok((dirty, largest)) => println!("repeat {repeat} stroke {index}: ok, {} events, largest flush {largest} dabs, dirty {dirty:?}, {:.1} ms", stroke.events.len(), started.elapsed().as_secs_f64() * 1000.0),
                Err(error) => {
                    println!("repeat {repeat} stroke {index}: FAILED: {error}");
                    println!("last submission: {}", sketch_gpu::renderer::last_submission());
                    return Err(error);
                }
            }
        }
    }
    Ok(())
}
