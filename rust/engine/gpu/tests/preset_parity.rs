//! CPU/GPU parity for the two Sketch_V2 presets the stage 2 GPU path must paint: SK2-06 (grainy wash) and
//! SK2-04 (2B powder, 500 px). Both presets load from the repo fixtures, and the pattern is copied into
//! `tests/fixtures`. Each size is a diameter override on the loaded preset, so 100, 500 and 1000 px run the same
//! settings. Both paths get the core's dab log, so the same dab list drives both. Needs a wgpu adapter.

use sketch_core::brush::kpp::KppDocument;
use sketch_core::brush::preset_load::{load_brush, BrushAssets, LoadedBrush};
use sketch_core::brush::texture::TextureConfig;
use sketch_core::brush::TextureBlendMode;
use sketch_core::{BrushConfig, CompositeStack, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{check_supported, gpu_dab_from_record, request_device, stroke_texture_offset, texture_mask_lut, GpuBrushRenderer, StrokeSettings, StrokeTexture};

const SK2_06: &[u8] = include_bytes!("../../core/fixtures/krita/sketch_v2_sketch_grainy.kpp");
const SK2_04: &[u8] = include_bytes!("../../core/fixtures/krita/sketch_v2_2b_shader.kpp");
const GRAIN: &[u8] = include_bytes!("fixtures/Graphite_RealGrain_01.png");
const STROKE_SEED: u64 = 7;
/// Parity bound from the plan: f16 coverage rounding plus the 8-bit store, at most 4/255 per channel.
const MAX_CHANNEL_DIFF: u8 = 4;

/// Loads a preset from its fixture bytes, with its grain pattern, and sets the brush diameter.
fn preset_config(kpp: &[u8], diameter: f32) -> BrushConfig {
    let settings = KppDocument::parse(kpp).expect("kpp").settings().expect("settings");
    let (name, pattern_bytes) = ("Graphite_RealGrain_01.png", GRAIN);
    let assets = BrushAssets { tip: None, pattern: Some((name.to_string(), pattern_bytes.to_vec())) };
    let loaded: LoadedBrush = load_brush(&settings, &BrushConfig::native_app_default(), &assets);
    let mut config = loaded.config;
    config.diameter = diameter;
    config
}

/// A curved stroke that spans most of a `side` x `side` canvas, with pressure varying along it.
fn stroke_events(side: f32) -> Vec<StrokeEvent> {
    let steps = 30;
    (0..steps)
        .map(|step| {
            let t = step as f32 / (steps - 1) as f32;
            let x = side * (0.15 + 0.7 * t);
            let y = side * (0.5 + 0.25 * (t * std::f32::consts::TAU).sin());
            StrokeEvent::new(x, y, 0.45 + 0.55 * t, t * 0.2)
        })
        .collect()
}

fn canvas_side(diameter: f32) -> u32 {
    (diameter * 2.0 + 64.0).ceil() as u32
}

/// The app path: the engine paints a composite stack over white paper, then the display is read.
fn cpu_display(config: &BrushConfig, events: &[StrokeEvent], side: u32) -> Vec<u8> {
    let mut stack = CompositeStack::with_background(side, side, [255, 255, 255, 255], true);
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(STROKE_SEED);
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

/// What the GPU path produced: the display and the layer, both read back after the stroke.
struct GpuOutput {
    display: Vec<u8>,
    layer: Vec<u8>,
}

/// The GPU path: the same engine calls on a scratch surface, with the dab log queued per event and flushed every
/// `events_per_frame` events, as the app's frame loop does. `events_per_frame` = 1 gives per-event painting.
fn gpu_output(config: &BrushConfig, events: &[StrokeEvent], side: u32, events_per_frame: usize) -> GpuOutput {
    check_supported(config).expect("config is in the ported subset");
    let (device, queue, _) = request_device().expect("a GPU adapter is needed for this test");
    let mut renderer = GpuBrushRenderer::new(device, queue, side, side);
    let lut = config.texture.as_ref().map(texture_mask_lut);
    let offset = config.texture.as_ref().map(|texture| stroke_texture_offset(texture, STROKE_SEED));
    let texture = config.texture.as_ref().zip(lut).zip(offset).map(|((texture, lut), offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset, scale: texture.scale, mode: texture.mode, soft: texture.use_soft_texturing, lut });
    renderer.begin_stroke(&StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: config.opacity, color: config.color, texture, image_tip: None }).expect("begin stroke");
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(STROKE_SEED);
    engine.enable_dab_log();
    let mut scratch = sketch_core::CanvasView::new(0, 0);
    for (index, event) in events.iter().enumerate() {
        if index == 0 {
            engine.begin_stroke(*event, &mut scratch);
        } else {
            engine.paint_to(*event, &mut scratch);
        }
        queue_logged_dabs(&mut engine, config, &mut renderer);
        if (index + 1) % events_per_frame == 0 {
            renderer.flush_frame();
        }
    }
    engine.finish_stroke(&mut scratch);
    queue_logged_dabs(&mut engine, config, &mut renderer);
    renderer.flush_frame();
    let mut layer_read = renderer.start_layer_readback();
    let layer = take_readback(&mut layer_read, renderer.device());
    GpuOutput { display: renderer.read_display(), layer }
}

fn queue_logged_dabs(engine: &mut PixelBrushEngine, config: &BrushConfig, renderer: &mut GpuBrushRenderer) {
    let dabs: Vec<_> = engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect();
    renderer.queue_dabs(&dabs);
}

/// Waits for an async readback the way the app will, polling each frame.
fn take_readback(pending: &mut sketch_gpu::PendingReadback, device: &wgpu::Device) -> Vec<u8> {
    loop {
        if let Some(result) = pending.try_take(device) {
            return result.expect("layer readback");
        }
    }
}

/// The app path, keeping the stack so the CPU layer (the truth) can be read.
fn cpu_stack(config: &BrushConfig, events: &[StrokeEvent], side: u32) -> CompositeStack {
    let mut stack = CompositeStack::with_background(side, side, [255, 255, 255, 255], true);
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(STROKE_SEED);
    for (index, event) in events.iter().enumerate() {
        if index == 0 {
            engine.begin_stroke_on_stack(*event, &mut stack);
        } else {
            engine.paint_to_stack(*event, &mut stack);
        }
    }
    engine.finish_stroke_on_stack(&mut stack);
    stack
}

/// Returns (max channel diff, painted pixel count) between the two displays.
fn diff(cpu: &[u8], gpu: &[u8]) -> (u8, usize) {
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
    (max, painted)
}

fn assert_preset_parity(kpp: &[u8], label: &str, diameter: f32) {
    let config = preset_config(kpp, diameter);
    assert!(config.texture.is_some(), "{label}: the preset must carry its grain texture");
    let side = canvas_side(diameter);
    let events = stroke_events(side as f32);
    let cpu = cpu_display(&config, &events, side);
    let gpu = gpu_output(&config, &events, side, 1).display;
    let (max, painted) = diff(&cpu, &gpu);
    eprintln!("{label} {diameter}px: max diff {max}/255, painted {painted} px");
    assert!(painted > 100, "{label} {diameter}px: the stroke should paint something, got {painted} px");
    assert!(max <= MAX_CHANNEL_DIFF, "{label} {diameter}px: CPU and GPU differ by {max}/255 (bound {MAX_CHANNEL_DIFF})");
}

#[test]
fn sk2_06_grainy_matches_cpu_at_100_500_1000px() {
    for diameter in [100.0, 500.0, 1000.0] {
        assert_preset_parity(SK2_06, "SK2-06", diameter);
    }
}

#[test]
fn sk2_04_powder_matches_cpu_at_100_500_1000px() {
    for diameter in [100.0, 500.0, 1000.0] {
        assert_preset_parity(SK2_04, "SK2-04", diameter);
    }
}

#[test]
fn texture_is_subtract_for_both_presets() {
    for kpp in [SK2_06, SK2_04] {
        let config = preset_config(kpp, 100.0);
        let texture: &TextureConfig = config.texture.as_ref().expect("texture");
        assert_eq!(texture.mode, TextureBlendMode::Subtract);
    }
}

/// Max channel diff between the CPU layer and the GPU layer readback, over every pixel.
fn layer_diff(stack: &CompositeStack, gpu_layer: &[u8], side: u32) -> u8 {
    let layer = stack.active_layer().expect("active layer");
    let mut max = 0u8;
    for y in 0..side {
        for x in 0..side {
            let cpu = layer.buffer.get_pixel(x, y).unwrap_or([0; 4]);
            let index = ((y * side + x) * 4) as usize;
            for channel in 0..4 {
                max = max.max(cpu[channel].abs_diff(gpu_layer[index + channel]));
            }
        }
    }
    max
}

#[test]
fn frame_batched_painting_matches_per_event_and_cpu_layer() {
    for (kpp, label) in [(SK2_04, "SK2-04"), (SK2_06, "SK2-06")] {
        let diameter = 500.0;
        let config = preset_config(kpp, diameter);
        let side = canvas_side(diameter);
        let events = stroke_events(side as f32);
        let per_event = gpu_output(&config, &events, side, 1);
        let batched = gpu_output(&config, &events, side, 4);
        let (batch_max, _) = diff(&per_event.display, &batched.display);
        assert!(batch_max <= MAX_CHANNEL_DIFF, "{label}: frame batches differ from per-event by {batch_max}/255");
        let stack = cpu_stack(&config, &events, side);
        let layer_max = layer_diff(&stack, &batched.layer, side);
        eprintln!("{label} 500px: batched vs per-event {batch_max}/255, CPU layer vs GPU layer readback {layer_max}/255");
        assert!(layer_max <= MAX_CHANNEL_DIFF, "{label}: GPU layer readback differs from the CPU layer by {layer_max}/255");
    }
}
