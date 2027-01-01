//! Blocking GPU paint + dirty-rect readback against CPU paint, for SK2-04 and SK2-06 at 100, 500 and 1000 px.
//! Run with `cargo run --release --example readback_bench --manifest-path rust/engine/gpu/Cargo.toml`.
//!
//! Each row times one unit of input. "per event" is one stroke event. "per 8 ms" is two events, the number of
//! events a 240 Hz pen sends in one 8 ms display frame. The CPU column is `paint_to_stack` for those events. The GPU
//! column is the whole app path for those events, all on one thread and blocking: queue dabs, flush (encode and
//! submit), wait for the GPU, copy the dirty rect into a mappable buffer, wait for the map, and write the rect into
//! a CPU `TiledCanvas` layer. The canvas is 2480 px square (the app's canvas scale); only the brush size changes.

use std::time::Instant;

use sketch_core::brush::kpp::KppDocument;
use sketch_core::brush::preset_load::{load_brush, BrushAssets};
use sketch_core::brush::tiled_canvas::TiledCanvas;
use sketch_core::{BrushConfig, CanvasView, CompositeStack, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{check_supported, gpu_dab_from_record, request_device, stroke_texture_offset, texture_mask_lut, GpuBrushRenderer, StrokeSettings, StrokeTexture};

const SK2_06: &[u8] = include_bytes!("../../core/fixtures/krita/sketch_v2_sketch_grainy.kpp");
const SK2_04: &[u8] = include_bytes!("../../core/fixtures/krita/sketch_v2_2b_shader.kpp");
const GRAIN: &[u8] = include_bytes!("../tests/fixtures/Graphite_RealGrain_01.png");
const SIDE: u32 = 2480;
const EVENTS: usize = 240;
const SIZES: [f32; 3] = [100.0, 500.0, 1000.0];
const UNITS: [(usize, &str); 2] = [(1, "per event"), (2, "per 8 ms (2 events)")];

fn preset_config(kpp: &[u8], diameter: f32) -> BrushConfig {
    let settings = KppDocument::parse(kpp).expect("kpp").settings().expect("settings");
    let assets = BrushAssets { tip: None, pattern: Some(("Graphite_RealGrain_01.png".into(), GRAIN.to_vec())) };
    let mut config = load_brush(&settings, &BrushConfig::native_app_default(), &assets).config;
    config.diameter = diameter;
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

/// Median and p95 of `values` in milliseconds.
fn median_p95(mut values: Vec<f64>) -> (f64, f64) {
    values.sort_by(|a, b| a.total_cmp(b));
    let median = values[values.len() / 2];
    let p95 = values[((values.len() as f64 * 0.95) as usize).min(values.len() - 1)];
    (median, p95)
}

fn bench_cpu(config: &BrushConfig, events: &[StrokeEvent], per_unit: usize) -> Vec<f64> {
    let mut stack = CompositeStack::with_background(SIDE, SIDE, [255, 255, 255, 255], true);
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    let mut times = Vec::new();
    for (unit, chunk) in events.chunks(per_unit).enumerate() {
        let start = Instant::now();
        for (offset, event) in chunk.iter().enumerate() {
            if unit == 0 && offset == 0 {
                engine.begin_stroke_on_stack(*event, &mut stack);
            } else {
                engine.paint_to_stack(*event, &mut stack);
            }
        }
        times.push(start.elapsed().as_secs_f64() * 1e3);
    }
    times
}

/// Blocking GPU unit: queue, flush, wait, dirty-rect readback, wait for the map, write into the CPU layer.
fn bench_gpu(config: &BrushConfig, events: &[StrokeEvent], per_unit: usize) -> Vec<f64> {
    check_supported(config).expect("ported subset");
    let (device, queue, _) = request_device().expect("GPU adapter");
    let mut renderer = GpuBrushRenderer::new(device, queue, SIDE, SIDE);
    let lut = config.texture.as_ref().map(texture_mask_lut);
    let offset = config.texture.as_ref().map(|texture| stroke_texture_offset(texture, 7));
    let texture = config.texture.as_ref().zip(lut).zip(offset).map(|((texture, lut), offset)| StrokeTexture { pattern: texture.pattern.as_ref(), offset, scale: texture.scale, mode: texture.mode, soft: texture.use_soft_texturing, lut });
    renderer.begin_stroke(&StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: config.opacity, color: config.color, texture, image_tip: None }).expect("begin stroke");
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    engine.enable_dab_log();
    let mut scratch = CanvasView::new(0, 0);
    let mut layer = TiledCanvas::new(SIDE, SIDE);
    let mut times = Vec::new();
    for (unit, chunk) in events.chunks(per_unit).enumerate() {
        let start = Instant::now();
        for (offset, event) in chunk.iter().enumerate() {
            if unit == 0 && offset == 0 {
                engine.begin_stroke(*event, &mut scratch);
            } else {
                engine.paint_to(*event, &mut scratch);
            }
            let dabs: Vec<_> = engine.take_dab_log().iter().filter_map(|record| gpu_dab_from_record(record, config)).collect();
            renderer.queue_dabs(&dabs);
        }
        if let Some(rect) = renderer.flush_frame() {
            let mut pending = renderer.start_layer_readback_rect(rect);
            let pixels = loop {
                let _ = renderer.device().poll(wgpu::PollType::wait_indefinitely());
                if let Some(result) = pending.try_take(renderer.device()) {
                    break result.expect("dirty-rect readback");
                }
            };
            layer.write_rgba_rect(rect.x, rect.y, rect.w, rect.h, &pixels, rect.w as usize * 4);
        }
        times.push(start.elapsed().as_secs_f64() * 1e3);
    }
    times
}

fn main() {
    println!("readback_bench: {SIDE}x{SIDE} canvas, {EVENTS} events, release build, blocking GPU readback");
    println!("| preset | brush px | unit | CPU median | CPU p95 | GPU median | GPU p95 |");
    println!("|---|---|---|---|---|---|---|");
    let events = events();
    for (kpp, label) in [(SK2_04, "SK2-04"), (SK2_06, "SK2-06")] {
        for size in SIZES {
            let config = preset_config(kpp, size);
            for (per_unit, unit_label) in UNITS {
                let (cpu_median, cpu_p95) = median_p95(bench_cpu(&config, &events, per_unit));
                let (gpu_median, gpu_p95) = median_p95(bench_gpu(&config, &events, per_unit));
                println!("| {label} | {size:.0} | {unit_label} | {cpu_median:.3} ms | {cpu_p95:.3} ms | {gpu_median:.3} ms | {gpu_p95:.3} ms |");
            }
        }
    }
}
