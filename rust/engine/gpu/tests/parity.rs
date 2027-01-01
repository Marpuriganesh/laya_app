//! Headless CPU/GPU parity on a small canvas: the core's app path (`paint_to_stack`) against the GPU path
//! fed with the core's dab log. Needs a Metal (or other wgpu) adapter; panics with the reason if none.

use std::sync::Arc;

use sketch_core::brush::texture::TextureConfig;
use sketch_core::brush::{PaintingMode, PatternData, TextureBlendMode};
use sketch_core::{BrushConfig, CompositeStack, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{check_supported, gpu_dab_from_record, request_device, stroke_texture_offset, texture_mask_lut, GpuBrushRenderer, StrokeSettings, StrokeTexture};

const SIZE: u32 = 96;

fn stroke_events() -> Vec<StrokeEvent> {
    (0..40)
        .map(|step| {
            let t = step as f32;
            StrokeEvent::new(12.0 + t * 1.7, 40.0 + (t * 0.3).sin() * 14.0, 0.4 + 0.6 * (t / 40.0), t * 0.02)
        })
        .collect()
}

fn wash_config(texture: Option<TextureConfig>) -> BrushConfig {
    BrushConfig { diameter: 14.0, spacing: 0.2, softness: 0.4, antialias: true, opacity: 0.7, flow: 0.8, painting_mode: PaintingMode::Wash, texture, ..BrushConfig::default() }
}

fn subtract_texture() -> TextureConfig {
    let bytes: Vec<u8> = (0..16 * 16).map(|i: u32| ((i * 37) % 256) as u8).collect();
    TextureConfig { pattern: Arc::new(PatternData::from_grayscale(16, 16, bytes)), mode: TextureBlendMode::Subtract, strength: 0.8, contrast: 1.4, neutral_point: 0.56, ..TextureConfig::default() }
}

/// The app path: engine painting into a composite stack, which recomposites the layer over paper.
fn cpu_display(config: &BrushConfig, events: &[StrokeEvent]) -> Vec<u8> {
    let mut stack = CompositeStack::with_background(SIZE, SIZE, [255, 255, 255, 255], true);
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    for (index, event) in events.iter().enumerate() {
        if index == 0 {
            engine.begin_stroke_on_stack(*event, &mut stack);
        } else {
            engine.paint_to_stack(*event, &mut stack);
        }
    }
    engine.finish_stroke_on_stack(&mut stack);
    stack.get_display_pixels().to_vec()
}

/// The GPU path: the same engine calls on a scratch surface, dab log converted and painted on the GPU.
fn gpu_display(config: &BrushConfig, events: &[StrokeEvent]) -> Vec<u8> {
    gpu_display_with(config, events, GpuFlush::PerEvent)
}

/// How the GPU side hands the dabs to the renderer.
#[derive(Clone, Copy, PartialEq)]
enum GpuFlush {
    /// `paint_dabs` once per event: the app's usual flush size.
    PerEvent,
    /// One dab per `paint_dabs`, so every submission holds one dab. The reference for the chunked path.
    PerDab,
    /// Every dab of the stroke queued and flushed in one `flush_frame`, so the renderer has to split it into submissions.
    OneFlush,
}

fn gpu_display_with(config: &BrushConfig, events: &[StrokeEvent], flush: GpuFlush) -> Vec<u8> {
    check_supported(config).expect("config is in the ported subset");
    let (device, queue, _) = request_device().expect("a GPU adapter is needed for this test");
    let mut renderer = GpuBrushRenderer::new(device, queue, SIZE, SIZE);
    let lut = config.texture.as_ref().map(texture_mask_lut);
    let offset = config.texture.as_ref().map(|texture| stroke_texture_offset(texture, 7));
    let texture = config.texture.as_ref().zip(lut).zip(offset).map(|((texture, lut), offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset, scale: texture.scale, mode: texture.mode, soft: texture.use_soft_texturing, lut });
    renderer.begin_stroke(&StrokeSettings { alpha_locked: false, painting: config.painting_mode, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: config.opacity, color: config.color, texture, image_tip: None }).expect("begin stroke");
    if flush == GpuFlush::OneFlush {
        let dabs = stroke_dabs(config, events);
        renderer.queue_dabs(&dabs);
        renderer.drain();
        return renderer.read_display();
    }
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    engine.enable_dab_log();
    let mut scratch = sketch_core::CanvasView::new(0, 0);
    for (index, event) in events.iter().enumerate() {
        if index == 0 {
            engine.begin_stroke(*event, &mut scratch);
        } else {
            engine.paint_to(*event, &mut scratch);
        }
        let dabs: Vec<_> = engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect();
        paint_in_flushes(&mut renderer, &dabs, flush);
    }
    engine.finish_stroke(&mut scratch);
    let dabs: Vec<_> = engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect();
    paint_in_flushes(&mut renderer, &dabs, flush);
    renderer.read_display()
}

fn paint_in_flushes(renderer: &mut GpuBrushRenderer, dabs: &[sketch_gpu::GpuDab], flush: GpuFlush) {
    match flush {
        GpuFlush::PerDab => dabs.iter().for_each(|dab| {
            renderer.paint_dabs(std::slice::from_ref(dab));
        }),
        _ => {
            renderer.paint_dabs(dabs);
        }
    }
}

/// Every dab the engine makes for the stroke, with no flush in between.
fn stroke_dabs(config: &BrushConfig, events: &[StrokeEvent]) -> Vec<sketch_gpu::GpuDab> {
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    engine.enable_dab_log();
    let mut scratch = sketch_core::CanvasView::new(0, 0);
    for (index, event) in events.iter().enumerate() {
        if index == 0 {
            engine.begin_stroke(*event, &mut scratch);
        } else {
            engine.paint_to(*event, &mut scratch);
        }
    }
    engine.finish_stroke(&mut scratch);
    engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect()
}

fn assert_parity(config: BrushConfig, label: &str) {
    let events = stroke_events();
    let cpu = cpu_display(&config, &events);
    let gpu = gpu_display(&config, &events);
    assert_eq!(cpu.len(), gpu.len());
    let mut max = 0u8;
    let mut painted = 0;
    for (a, b) in cpu.chunks_exact(4).zip(gpu.chunks_exact(4)) {
        if a != [255, 255, 255, 255] {
            painted += 1;
        }
        for channel in 0..4 {
            max = max.max(a[channel].abs_diff(b[channel]));
        }
    }
    assert!(painted > 100, "{label}: the stroke should paint something, got {painted} pixels");
    // Coverage is f16 on the GPU, so a few LSB of rounding per pixel is expected. More than that is a bug.
    assert!(max <= 4, "{label}: CPU and GPU differ by {max} (max channel)");
}

#[test]
fn wash_auto_circle_matches_cpu() {
    assert_parity(wash_config(None), "plain wash");
}

#[test]
fn wash_with_subtract_texture_matches_cpu() {
    assert_parity(wash_config(Some(subtract_texture())), "subtract texture");
}

/// Three laps of a circle: about 1100 dabs, enough that one buildup flush spans several submissions.
fn dense_loop_events() -> Vec<StrokeEvent> {
    (0..1200)
        .map(|step| {
            let angle = step as f32 / 400.0 * std::f32::consts::TAU;
            StrokeEvent::new(48.0 + 30.0 * angle.cos(), 48.0 + 30.0 * angle.sin(), 0.6, step as f32 * 0.01)
        })
        .collect()
}

fn buildup_config() -> BrushConfig {
    BrushConfig { diameter: 10.0, spacing: 0.05, softness: 0.4, antialias: true, opacity: 0.8, flow: 0.9, painting_mode: PaintingMode::Buildup, ..BrushConfig::default() }
}

/// A buildup flush longer than one submission: the renderer splits it, and the pixels must match both the CPU and a
/// reference that submits one dab at a time.
#[test]
fn buildup_flush_matches_cpu_and_unchunked() {
    let config = buildup_config();
    let events = dense_loop_events();
    assert!(stroke_dabs(&config, &events).len() > 3 * sketch_gpu::BUILDUP_DABS_PER_SUBMIT, "the flush must span several submissions");
    let cpu = cpu_display(&config, &events);
    let one_flush = gpu_display_with(&config, &events, GpuFlush::OneFlush);
    let unchunked = gpu_display_with(&config, &events, GpuFlush::PerDab);
    assert!(one_flush == unchunked, "chunked buildup must be byte-identical to one dab per submission");
    let mut max = 0u8;
    for (a, b) in cpu.chunks_exact(4).zip(one_flush.chunks_exact(4)) {
        for channel in 0..4 {
            max = max.max(a[channel].abs_diff(b[channel]));
        }
    }
    assert!(max <= 4, "buildup: CPU and GPU differ by {max} (max channel)");
}
