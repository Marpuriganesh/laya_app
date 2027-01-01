//! Per-event and per-frame cost, CPU stack painting against the GPU frame path, for SK2-04 and SK2-06 at 500 px.
//! Run with `cargo run --release --example stroke_bench --manifest-path rust/engine/gpu/Cargo.toml`.
//! The CPU column is `paint_to_stack` (the app path). The GPU columns are the main-thread queue cost, the flush
//! (encode and submit, no wait), the GPU finish (the flush plus a wait), and the layer readback start and take.
//! The presets come from the repo fixtures, the same as the parity tests.

use std::time::Instant;

use sketch_core::brush::kpp::KppDocument;
use sketch_core::brush::preset_load::{load_brush, BrushAssets};
use sketch_core::{BrushConfig, CompositeStack, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{check_supported, gpu_dab_from_record, request_device, stroke_texture_offset, texture_mask_lut, GpuBrushRenderer, StrokeSettings, StrokeTexture};

const SK2_06: &[u8] = include_bytes!("../../core/fixtures/krita/sketch_v2_sketch_grainy.kpp");
const SK2_04: &[u8] = include_bytes!("../../core/fixtures/krita/sketch_v2_2b_shader.kpp");
const GRAIN: &[u8] = include_bytes!("../tests/fixtures/Graphite_RealGrain_01.png");
const DIAMETER: f32 = 500.0;
const SIDE: u32 = 2480;
const EVENTS: usize = 240;
const EVENTS_PER_FRAME: usize = 1;

fn preset_config(kpp: &[u8]) -> BrushConfig {
    let settings = KppDocument::parse(kpp).expect("kpp").settings().expect("settings");
    let assets = BrushAssets { tip: None, pattern: Some(("Graphite_RealGrain_01.png".into(), GRAIN.to_vec())) };
    let mut config = load_brush(&settings, &BrushConfig::native_app_default(), &assets).config;
    config.diameter = DIAMETER;
    config
}

fn events() -> Vec<StrokeEvent> {
    (0..EVENTS)
        .map(|step| {
            let t = step as f32 / (EVENTS - 1) as f32;
            StrokeEvent::new(SIDE as f32 * (0.2 + 0.6 * t), SIDE as f32 * (0.5 + 0.2 * (t * 6.28).sin()), 0.5 + 0.5 * t, t * 1.0)
        })
        .collect()
}

fn stats(mut values: Vec<f64>) -> (f64, f64, f64) {
    values.sort_by(|a, b| a.total_cmp(b));
    let median = values[values.len() / 2];
    let p95 = values[(values.len() as f64 * 0.95) as usize];
    let max = *values.last().unwrap_or(&0.0);
    (median, p95, max)
}

fn print_row(label: &str, values: Vec<f64>) {
    let (median, p95, max) = stats(values);
    println!("  {label:<26} median {median:7.3} ms   p95 {p95:7.3} ms   max {max:7.3} ms");
}

fn bench_cpu(config: &BrushConfig, events: &[StrokeEvent]) -> Vec<f64> {
    let mut stack = CompositeStack::with_background(SIDE, SIDE, [255, 255, 255, 255], true);
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    let mut times = Vec::new();
    for (index, event) in events.iter().enumerate() {
        let start = Instant::now();
        if index == 0 {
            engine.begin_stroke_on_stack(*event, &mut stack);
        } else {
            engine.paint_to_stack(*event, &mut stack);
        }
        times.push(start.elapsed().as_secs_f64() * 1e3);
    }
    times
}

struct GpuTimes {
    queue: Vec<f64>,
    flush: Vec<f64>,
    finish: Vec<f64>,
    readback_start: f64,
    readback_take: f64,
}

fn bench_gpu(config: &BrushConfig, events: &[StrokeEvent]) -> GpuTimes {
    check_supported(config).expect("ported subset");
    let (device, queue, adapter) = request_device().expect("GPU adapter");
    eprintln!("adapter: {adapter}");
    let mut renderer = GpuBrushRenderer::new(device, queue, SIDE, SIDE);
    let lut = config.texture.as_ref().map(texture_mask_lut);
    let offset = config.texture.as_ref().map(|texture| stroke_texture_offset(texture, 7));
    let texture = config.texture.as_ref().zip(lut).zip(offset).map(|((texture, lut), offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset, scale: texture.scale, mode: texture.mode, soft: texture.use_soft_texturing, lut });
    renderer.begin_stroke(&StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: config.opacity, color: config.color, texture, image_tip: None }).expect("begin stroke");
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    engine.enable_dab_log();
    let mut scratch = sketch_core::CanvasView::new(0, 0);
    let mut times = GpuTimes { queue: Vec::new(), flush: Vec::new(), finish: Vec::new(), readback_start: 0.0, readback_take: 0.0 };
    for (index, event) in events.iter().enumerate() {
        let start = Instant::now();
        if index == 0 {
            engine.begin_stroke(*event, &mut scratch);
        } else {
            engine.paint_to(*event, &mut scratch);
        }
        let dabs: Vec<_> = engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect();
        renderer.queue_dabs(&dabs);
        times.queue.push(start.elapsed().as_secs_f64() * 1e3);
        if (index + 1) % EVENTS_PER_FRAME == 0 {
            let flush_start = Instant::now();
            renderer.flush_frame();
            let flush_ms = flush_start.elapsed().as_secs_f64() * 1e3;
            times.flush.push(flush_ms);
            let finish_start = Instant::now();
            let _ = renderer.device().poll(wgpu::PollType::wait_indefinitely());
            times.finish.push(flush_ms + finish_start.elapsed().as_secs_f64() * 1e3);
        }
    }
    let start = Instant::now();
    let mut pending = renderer.start_layer_readback();
    times.readback_start = start.elapsed().as_secs_f64() * 1e3;
    let take_start = Instant::now();
    loop {
        if let Some(result) = pending.try_take(renderer.device()) {
            result.expect("layer readback");
            break;
        }
    }
    times.readback_take = take_start.elapsed().as_secs_f64() * 1e3;
    times
}

fn main() {
    println!("stroke_bench: {SIDE}x{SIDE} canvas (square, not the 2480x3508 app canvas), {DIAMETER} px brush, {EVENTS} events, {EVENTS_PER_FRAME} event(s) per GPU frame, release build");
    let events = events();
    for (kpp, label) in [(SK2_04, "SK2-04 2B powder"), (SK2_06, "SK2-06 grainy")] {
        let config = preset_config(kpp);
        println!("{label}");
        print_row("CPU paint_to_stack", bench_cpu(&config, &events));
        let gpu = bench_gpu(&config, &events);
        print_row("GPU queue (main thread)", gpu.queue);
        print_row("GPU flush (submit, no wait)", gpu.flush);
        print_row("GPU finish (flush + wait)", gpu.finish);
        println!("  layer readback start {:.3} ms, take (full {SIDE}x{SIDE}) {:.3} ms", gpu.readback_start, gpu.readback_take);
    }
}
