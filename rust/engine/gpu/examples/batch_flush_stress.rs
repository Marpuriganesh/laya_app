//! Flushes each recorded stroke's dabs in large batches (one `flush_frame` per batch, no waits between them), the way
//! a stalled app frame would. Used to find the dab count one buildup submission can carry before the device is lost.
//!
//! Run: `cargo run --release -p sketch_gpu --example batch_flush_stress -- <recording-folder> <batch-dabs>`

#[path = "../src/bin/gpu_proto/recording.rs"]
mod recording;

use std::path::PathBuf;

use sketch_core::{CanvasView, PixelBrushEngine};
use sketch_gpu::{check_supported, gpu_dab_from_record, stroke_texture_offset, texture_mask_lut, CanvasPresenter, GpuBrushRenderer, GpuDab, StrokeSettings, StrokeTexture};

use recording::StrokeInput;

/// Every dab the engine produces for one stroke, as GPU instances, without flushing in between.
fn all_dabs(stroke: &StrokeInput) -> Vec<GpuDab> {
    let texture_data = stroke.config.texture.as_ref().map(|texture| (texture, texture_mask_lut(texture), stroke_texture_offset(texture, stroke.seed)));
    let mut engine = PixelBrushEngine::new(stroke.config.clone());
    engine.set_stroke_seed(stroke.seed);
    engine.set_canvas_px_per_point(stroke.canvas_px_per_point);
    engine.set_geometry_only(true);
    engine.enable_dab_log();
    let mut scratch = CanvasView::new(0, 0);
    let mut out = Vec::new();
    for (index, event) in stroke.events.iter().enumerate() {
        if index == 0 {
            engine.begin_stroke(*event, &mut scratch);
        } else {
            engine.paint_to(*event, &mut scratch);
        }
        out.extend(engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, &stroke.config)));
    }
    engine.finish_stroke(&mut scratch);
    out.extend(engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, &stroke.config)));
    engine.end_stroke();
    let _ = texture_data;
    out
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(args.next().ok_or("usage: batch_flush_stress <recording-folder> <batch-dabs>")?);
    let batch: usize = args.next().ok_or("batch size")?.parse().map_err(|error| format!("batch: {error}"))?;
    // Optional diameter override in px, to stress large dabs (the recording's own diameter when absent).
    let diameter: Option<f32> = args.next().map(|text| text.parse().map_err(|error| format!("diameter: {error}"))).transpose()?;
    let mut take = recording::load_take(&folder)?;
    if let Some(diameter) = diameter {
        for stroke in &mut take.strokes {
            stroke.config.diameter = diameter;
        }
    }
    let presenter = CanvasPresenter::new_offscreen()?;
    let (device, queue) = presenter.shared_device();
    let mut renderer = GpuBrushRenderer::new(device.clone(), queue.clone(), take.width, take.height);
    for (index, stroke) in take.strokes.iter().enumerate() {
        check_supported(&stroke.config)?;
        let texture_data = stroke.config.texture.as_ref().map(|texture| (texture, texture_mask_lut(texture), stroke_texture_offset(texture, stroke.seed)));
        let texture = texture_data.as_ref().map(|(texture, lut, offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset: *offset, scale: texture.scale, mode: texture.mode, soft: texture.use_soft_texturing, lut: *lut });
        let settings = StrokeSettings { alpha_locked: false, painting: stroke.config.painting_mode, erase: sketch_gpu::erases(&stroke.config), blend_mode: stroke.config.blend_mode, opacity: stroke.config.opacity, color: stroke.config.color, texture, image_tip: None };
        let dabs = all_dabs(stroke);
        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        renderer.begin_stroke(&settings)?;
        let mut dirty = None;
        for chunk in dabs.chunks(batch.max(1)) {
            renderer.queue_dabs(chunk);
            dirty = [dirty, renderer.flush_frame()].into_iter().flatten().reduce(|a, b| {
                let x0 = a.x.min(b.x);
                let y0 = a.y.min(b.y);
                let x1 = (a.x + a.w).max(b.x + b.w);
                let y1 = (a.y + a.h).max(b.y + b.h);
                sketch_gpu::DirtyRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
            }).or(dirty);
        }
        renderer.drain();
        let validation = pollster::block_on(validation_scope.pop());
        let health = presenter.check_healthy();
        println!("stroke {index}: {} dabs, batch {batch}, dirty {dirty:?}, validation {validation:?}, health {health:?}", dabs.len());
        health?;
        if let Some(error) = validation {
            return Err(format!("validation: {error}"));
        }
        renderer.wait_for_gpu();
    }
    Ok(())
}
