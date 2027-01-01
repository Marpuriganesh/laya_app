//! Per-event cost of an image tip (`bokey_circle.gbr`, decoded by the app's decode path), CPU stack painting against
//! the GPU frame path, at 100 and 500 px. Run with
//! `cargo run --release --example image_tip_bench --manifest-path rust/engine/gpu/Cargo.toml`.
//! The CPU column is `paint_to_stack` (the app path, main thread). The GPU columns are the main-thread queue cost
//! (engine in geometry-only mode, dab log converted), the flush (submit, no wait), and the flush plus a wait.

use std::sync::Arc;
use std::time::Instant;

use sketch_core::brush::preset_load::decode_tip_file;
use sketch_core::brush::tip::BrushTipType;
use sketch_core::{BrushConfig, CompositeStack, PaintingMode, PixelBrushEngine, StrokeEvent};
use sketch_gpu::{check_supported, gpu_dab_from_record, request_device, GpuBrushRenderer, StrokeSettings};

const BOKEY: &[u8] = include_bytes!("../../../../resources/brushes/bokey_circle.gbr");
const SIDE: u32 = 2480;
const EVENTS: usize = 240;

fn config(diameter: f32) -> BrushConfig {
    let tip = decode_tip_file("bokey_circle.gbr", BOKEY).expect("bokey_circle.gbr decodes");
    BrushConfig {
        diameter,
        spacing: 0.15,
        painting_mode: PaintingMode::Wash,
        tip_type: BrushTipType::Predefined { tip_data: Arc::new(tip), scale: 1.0, angle_radians: 0.0 },
        ..BrushConfig::default()
    }
}

fn events() -> Vec<StrokeEvent> {
    (0..EVENTS)
        .map(|step| {
            let t = step as f32 / (EVENTS - 1) as f32;
            StrokeEvent::new(SIDE as f32 * (0.2 + 0.6 * t), SIDE as f32 * (0.5 + 0.2 * (t * 6.28).sin()), 0.5 + 0.5 * t, t * 1.0)
        })
        .collect()
}

fn median_p95(mut values: Vec<f64>) -> (f64, f64) {
    values.sort_by(|a, b| a.total_cmp(b));
    (values[values.len() / 2], values[(values.len() as f64 * 0.95) as usize])
}

fn row(label: &str, values: Vec<f64>) {
    let total: f64 = values.iter().sum();
    let mean = total / values.len() as f64;
    let (median, p95) = median_p95(values);
    println!("  {label:<30} median {median:8.4} ms   p95 {p95:8.4} ms   mean {mean:8.4} ms   stroke total {total:8.3} ms");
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
}

fn bench_gpu(config: &BrushConfig, events: &[StrokeEvent]) -> GpuTimes {
    check_supported(config).expect("ported subset");
    let (device, queue, adapter) = request_device().expect("GPU adapter");
    eprintln!("adapter: {adapter}");
    let mut renderer = GpuBrushRenderer::new(device, queue, SIDE, SIDE);
    let image_tip = match &config.tip_type {
        BrushTipType::Predefined { tip_data, .. } => Some(tip_data.as_ref()),
        BrushTipType::Auto { .. } => None,
    };
    renderer.begin_stroke(&StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: config.opacity, color: config.color, texture: None, image_tip }).expect("begin stroke");
    let mut engine = PixelBrushEngine::new(config.clone());
    engine.set_stroke_seed(7);
    engine.enable_dab_log();
    let mut scratch = sketch_core::CanvasView::new(0, 0);
    let mut times = GpuTimes { queue: Vec::new(), flush: Vec::new(), finish: Vec::new() };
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
        let flush_start = Instant::now();
        renderer.flush_frame();
        let flush_ms = flush_start.elapsed().as_secs_f64() * 1e3;
        times.flush.push(flush_ms);
        let finish_start = Instant::now();
        let _ = renderer.device().poll(wgpu::PollType::wait_indefinitely());
        times.finish.push(flush_ms + finish_start.elapsed().as_secs_f64() * 1e3);
    }
    times
}

fn main() {
    println!("image_tip_bench: bokey_circle.gbr, {SIDE}x{SIDE} canvas, {EVENTS} events, one flush per event, release build");
    let events = events();
    for diameter in [100.0_f32, 500.0] {
        let config = config(diameter);
        println!("image tip, {diameter} px (dabs on {} of {EVENTS} events)", events.len());
        row("CPU paint_to_stack", bench_cpu(&config, &events));
        let gpu = bench_gpu(&config, &events);
        row("GPU queue (main thread)", gpu.queue);
        row("GPU flush (submit, no wait)", gpu.flush);
        row("GPU finish (flush + wait)", gpu.finish);
    }
}
