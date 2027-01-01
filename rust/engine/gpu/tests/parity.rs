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
    check_supported(config).expect("config is in the ported subset");
    let (device, queue, _) = request_device().expect("a GPU adapter is needed for this test");
    let mut renderer = GpuBrushRenderer::new(device, queue, SIZE, SIZE);
    let lut = config.texture.as_ref().map(texture_mask_lut);
    let offset = config.texture.as_ref().map(|texture| stroke_texture_offset(texture, 7));
    let texture = config.texture.as_ref().zip(lut).zip(offset).map(|((texture, lut), offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset, scale: texture.scale, mode: texture.mode, soft: texture.use_soft_texturing, lut });
    renderer.begin_stroke(&StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: config.opacity, color: config.color, texture, image_tip: None }).expect("begin stroke");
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
        renderer.paint_dabs(&dabs);
    }
    engine.finish_stroke(&mut scratch);
    let dabs: Vec<_> = engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect();
    renderer.paint_dabs(&dabs);
    renderer.read_display()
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
