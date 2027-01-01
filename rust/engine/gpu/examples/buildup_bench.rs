//! Per-frame cost of buildup versus wash strokes, GPU against the CPU engine, headless.
//! Replays a recording's strokes (default: every stroke in the folder) and one synthetic fast stroke built from the
//! first recorded config. Each frame is `EVENTS_PER_FRAME` pen events; GPU frames include the engine's dab generation,
//! the queue, the flush and a wait, so the number is the cost the app's frame loop would see.
//!
//! Run: `cargo run --release -p sketch_gpu --example buildup_bench -- <recording-folder>`

#[path = "../src/bin/gpu_proto/recording.rs"]
#[allow(dead_code)]
mod recording;

use std::path::PathBuf;
use std::time::Instant;

use sketch_core::brush::PaintingMode;
use sketch_core::{BrushConfig, CanvasView, CompositeStack, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{check_supported, gpu_dab_from_record, request_device, stroke_texture_offset, texture_mask_lut, GpuBrushRenderer, StrokeSettings, StrokeTexture};

use recording::StrokeInput;

const EVENTS_PER_FRAME: usize = 4;

fn stats(mut values: Vec<f64>) -> (f64, f64, f64) {
    values.sort_by(|a, b| a.total_cmp(b));
    let median = values[values.len() / 2];
    let p95 = values[((values.len() as f64 * 0.95) as usize).min(values.len() - 1)];
    (median, p95, *values.last().unwrap_or(&0.0))
}

/// Median of the first and last quarter of the frames: a cost that grows with stroke length shows as last >> first.
fn quarter_medians(frames: &[f64]) -> (f64, f64) {
    let quarter = (frames.len() / 4).max(1);
    let first = stats(frames[..quarter].to_vec()).0;
    let last = stats(frames[frames.len() - quarter..].to_vec()).0;
    (first, last)
}

fn print_row(label: &str, frames: Vec<f64>, total_ms: f64, dabs: usize) {
    let (first, last) = quarter_medians(&frames);
    let (median, p95, max) = stats(frames);
    println!("  {label:<14} frame median {median:8.3} ms  p95 {p95:8.3} ms  max {max:8.3} ms  | first quarter {first:7.3}  last quarter {last:7.3}  | stroke total {total_ms:9.2} ms  dabs {dabs}");
}

/// A fast zigzag across the whole canvas: `sweeps` horizontal passes, about 5 px per event, 4 ms apart.
/// Bounding boxes of consecutive frames stay small, but the stroke's union spans the canvas.
fn synthetic_events(width: u32, height: u32, sweeps: usize) -> Vec<StrokeEvent> {
    let per_sweep = (width as usize / 5).max(2);
    let total = per_sweep * sweeps;
    (0..total)
        .map(|step| {
            let sweep = step / per_sweep;
            let t = (step % per_sweep) as f32 / (per_sweep - 1) as f32;
            let x = if sweep % 2 == 0 { t } else { 1.0 - t };
            let y = height as f32 * (0.1 + 0.8 * (sweep as f32 / sweeps.max(2) as f32 * 1.0));
            StrokeEvent::new(width as f32 * (0.05 + 0.9 * x), y, 0.6, step as f32 * 0.004)
        })
        .collect()
}

fn cpu_frames(config: &BrushConfig, events: &[StrokeEvent], width: u32, height: u32) -> (Vec<f64>, f64) {
    let mut stack = CompositeStack::with_background(width, height, [255, 255, 255, 255], true);
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    let mut frames = Vec::new();
    let total = Instant::now();
    for chunk_start in (0..events.len()).step_by(EVENTS_PER_FRAME) {
        let start = Instant::now();
        for (offset, event) in events[chunk_start..(chunk_start + EVENTS_PER_FRAME).min(events.len())].iter().enumerate() {
            if chunk_start + offset == 0 {
                engine.begin_stroke_on_stack(*event, &mut stack);
            } else {
                engine.paint_to_stack(*event, &mut stack);
            }
        }
        frames.push(start.elapsed().as_secs_f64() * 1e3);
    }
    engine.finish_stroke_on_stack(&mut stack);
    (frames, total.elapsed().as_secs_f64() * 1e3)
}

fn gpu_frames(config: &BrushConfig, events: &[StrokeEvent], width: u32, height: u32) -> Result<(Vec<f64>, f64, usize), String> {
    check_supported(config)?;
    let (device, queue, _) = request_device()?;
    let mut renderer = GpuBrushRenderer::new(device, queue, width, height);
    let lut = config.texture.as_ref().map(texture_mask_lut);
    let offset = config.texture.as_ref().map(|texture| stroke_texture_offset(texture, 7));
    let texture = config.texture.as_ref().zip(lut).zip(offset).map(|((texture, lut), offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset, scale: texture.scale, mode: texture.mode, soft: texture.use_soft_texturing, lut });
    let settings = StrokeSettings { alpha_locked: false, painting: config.painting_mode, erase: false, blend_mode: config.blend_mode, opacity: config.opacity, color: config.color, texture, image_tip: None };
    renderer.begin_stroke(&settings)?;
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    engine.enable_dab_log();
    let mut scratch = CanvasView::new(0, 0);
    let mut frames = Vec::new();
    let mut dab_count = 0;
    let total = Instant::now();
    for chunk_start in (0..events.len()).step_by(EVENTS_PER_FRAME) {
        let start = Instant::now();
        for (offset, event) in events[chunk_start..(chunk_start + EVENTS_PER_FRAME).min(events.len())].iter().enumerate() {
            if chunk_start + offset == 0 {
                engine.begin_stroke(*event, &mut scratch);
            } else {
                engine.paint_to(*event, &mut scratch);
            }
            let dabs: Vec<_> = engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect();
            dab_count += dabs.len();
            renderer.queue_dabs(&dabs);
        }
        renderer.flush_frame();
        renderer.wait_for_gpu();
        frames.push(start.elapsed().as_secs_f64() * 1e3);
    }
    renderer.drain();
    renderer.wait_for_gpu();
    Ok((frames, total.elapsed().as_secs_f64() * 1e3, dab_count))
}

/// Cost of one release-tail preview (the app's overlay recomputes it on redraw) on a full-canvas stack after a stroke.
fn tail_preview_ms(config: &BrushConfig, events: &[StrokeEvent], width: u32, height: u32) -> f64 {
    let mut stack = CompositeStack::with_background(width, height, [255, 255, 255, 255], true);
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    engine.begin_stroke_on_stack(events[0], &mut stack);
    for event in &events[1..] {
        engine.paint_to_stack(*event, &mut stack);
    }
    let calls = 5;
    let start = Instant::now();
    for _ in 0..calls {
        let _ = engine.preview_release_tail(&stack);
    }
    start.elapsed().as_secs_f64() * 1e3 / calls as f64
}

/// Cost of the GPU's lift readback when its rect is the whole canvas (the app reads the stroke's bounding rect at lift).
fn full_canvas_readback_ms(width: u32, height: u32) -> Result<f64, String> {
    let (device, queue, _) = request_device()?;
    let renderer = GpuBrushRenderer::new(device, queue, width, height);
    let mut pending = renderer.start_layer_readback_rect(sketch_gpu::DirtyRect { x: 0, y: 0, w: width, h: height });
    let start = Instant::now();
    loop {
        if let Some(result) = pending.try_take(renderer.device()) {
            result?;
            break;
        }
    }
    Ok(start.elapsed().as_secs_f64() * 1e3)
}

/// The CPU layer's pixels after the stroke (the active layer, as the app's parity tests read it).
fn cpu_layer_pixels(config: &BrushConfig, events: &[StrokeEvent], width: u32, height: u32) -> Vec<u8> {
    let mut stack = CompositeStack::with_background(width, height, [255, 255, 255, 255], true);
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    engine.begin_stroke_on_stack(events[0], &mut stack);
    for event in &events[1..] {
        engine.paint_to_stack(*event, &mut stack);
    }
    engine.finish_stroke_on_stack(&mut stack);
    let active = stack.active_layer_id.clone();
    let layer = stack.layers.iter().find(|layer| layer.id == active).expect("active layer");
    layer.buffer.copy_rgba_rect(0, 0, width, height).expect("layer pixels")
}

/// The GPU layer's pixels after the same stroke, read back whole. Per-frame flush and wait, as `gpu_frames` does.
fn gpu_layer_pixels(config: &BrushConfig, events: &[StrokeEvent], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let (device, queue, _) = request_device()?;
    let mut renderer = GpuBrushRenderer::new(device, queue, width, height);
    // The CPU layer starts with the canvas background (not transparent), so the GPU layer starts from the same pixels.
    let initial = CompositeStack::with_background(width, height, [255, 255, 255, 255], true);
    let active = initial.active_layer_id.clone();
    let initial_pixels = initial.layers.iter().find(|layer| layer.id == active).expect("active layer").buffer.copy_rgba_rect(0, 0, width, height).expect("initial pixels");
    renderer.upload_layer(&initial_pixels, width as usize * 4)?;
    let lut = config.texture.as_ref().map(texture_mask_lut);
    let offset = config.texture.as_ref().map(|texture| stroke_texture_offset(texture, 7));
    let texture = config.texture.as_ref().zip(lut).zip(offset).map(|((texture, lut), offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset, scale: texture.scale, mode: texture.mode, soft: texture.use_soft_texturing, lut });
    renderer.begin_stroke(&StrokeSettings { alpha_locked: false, painting: config.painting_mode, erase: sketch_gpu::erases(config), blend_mode: config.blend_mode, opacity: config.opacity, color: config.color, texture, image_tip: None })?;
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    engine.enable_dab_log();
    let mut scratch = CanvasView::new(0, 0);
    for (index, event) in events.iter().enumerate() {
        if index == 0 {
            engine.begin_stroke(*event, &mut scratch);
        } else {
            engine.paint_to(*event, &mut scratch);
        }
        let dabs: Vec<_> = engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect();
        renderer.queue_dabs(&dabs);
        renderer.flush_frame();
        renderer.wait_for_gpu();
    }
    // The lift: the release tail's dabs, as the app's `end` queues them, then every queued dab reaches the layer.
    engine.finish_stroke(&mut scratch);
    let tail: Vec<_> = engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect();
    renderer.queue_dabs(&tail);
    renderer.drain();
    let mut pending = renderer.start_layer_readback();
    loop {
        if let Some(result) = pending.try_take(renderer.device()) {
            return result;
        }
    }
}

/// Largest per-channel difference between two RGBA8 buffers.
fn max_diff(a: &[u8], b: &[u8]) -> u8 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
}

fn report(label: &str, config: &BrushConfig, events: &[StrokeEvent], width: u32, height: u32) -> Result<(), String> {
    println!("{label}: {} events, {EVENTS_PER_FRAME} events per frame, canvas {width}x{height}", events.len());
    let (cpu, cpu_total) = cpu_frames(config, events, width, height);
    print_row("CPU engine", cpu, cpu_total, 0);
    let (gpu, gpu_total, dabs) = gpu_frames(config, events, width, height)?;
    print_row("GPU", gpu, gpu_total, dabs);
    Ok(())
}

/// Whole-stroke totals (ms) for buildup at several diameters and spacings, on the long full-canvas stroke.
fn sweep(first: &BrushConfig, width: u32, height: u32) -> Result<(), String> {
    let events = synthetic_events(width, height, 2);
    for diameter in [3.0_f32, 10.0, 30.0, 100.0, 300.0, 500.0] {
        for spacing in [0.15_f32, 0.5, 1.0] {
            let config = BrushConfig { painting_mode: PaintingMode::Buildup, diameter, spacing, ..first.clone() };
            let (_, cpu_total) = cpu_frames(&config, &events, width, height);
            let (gpu_frames_ms, gpu_total, dabs) = gpu_frames(&config, &events, width, height)?;
            let (gpu_median, _, _) = stats(gpu_frames_ms);
            println!("sweep d={diameter:6.1} s={spacing:4.2}: dabs {dabs:8}  CPU {cpu_total:9.2} ms  GPU {gpu_total:9.2} ms  GPU frame median {gpu_median:7.3} ms  ratio GPU/CPU {:6.1}", gpu_total / cpu_total.max(1e-6));
        }
    }
    Ok(())
}

/// Pixel difference of the GPU layer against the CPU layer, per diameter (the parity bound is 4/255 per channel).
fn parity_sweep(first: &BrushConfig, width: u32, height: u32) -> Result<(), String> {
    let events = synthetic_events(width, height, 2);
    for diameter in [3.0_f32, 30.0, 100.0, 300.0] {
        let config = BrushConfig { painting_mode: PaintingMode::Buildup, diameter, ..first.clone() };
        let cpu = cpu_layer_pixels(&config, &events, width, height);
        let gpu = gpu_layer_pixels(&config, &events, width, height)?;
        let (mut count, mut bounds) = (0usize, (u32::MAX, u32::MAX, 0u32, 0u32));
        for (index, (a, b)) in cpu.chunks_exact(4).zip(gpu.chunks_exact(4)).enumerate() {
            if a != b {
                count += 1;
                let (x, y) = (index as u32 % width, index as u32 / width);
                bounds = (bounds.0.min(x), bounds.1.min(y), bounds.2.max(x), bounds.3.max(y));
            }
        }
        println!("parity d={diameter:6.1}: max channel diff {}/255, {count} px differ, bbox {bounds:?}", max_diff(&cpu, &gpu));
    }
    Ok(())
}

fn main() -> Result<(), String> {
    let folder = PathBuf::from(std::env::args().nth(1).ok_or("usage: buildup_bench <recording-folder>")?);
    let take = recording::load_take(&folder)?;
    for (index, stroke) in take.strokes.iter().enumerate() {
        let StrokeInput { config, events, .. } = stroke;
        report(&format!("recording stroke {index} ({:?})", config.painting_mode), config, events, take.width, take.height)?;
    }
    let first = &take.strokes.first().ok_or("recording has no strokes")?.config;
    let buildup = BrushConfig { painting_mode: PaintingMode::Buildup, ..first.clone() };
    let wash = BrushConfig { painting_mode: PaintingMode::Wash, ..first.clone() };
    let events = synthetic_events(take.width, take.height, 4);
    report("synthetic long fast buildup", &buildup, &events, take.width, take.height)?;
    report("synthetic long fast wash", &wash, &events, take.width, take.height)?;
    sweep(first, take.width, take.height)?;
    parity_sweep(first, take.width, take.height)?;
    println!("release-tail preview (CPU, full canvas, per call): {:.3} ms", tail_preview_ms(&buildup, &events, take.width, take.height));
    println!("lift readback of full canvas (GPU, take only): {:.3} ms", full_canvas_readback_ms(take.width, take.height)?);
    Ok(())
}
