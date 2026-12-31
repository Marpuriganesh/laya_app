//! GPU brush prototype benchmark. For each brush diameter, replays a recording on the CPU core (app
//! path) and on the GPU (core dab list + wgpu), then prints timings, the pixel diff, and writes PNGs.
//!
//! Usage (release, from the repo root):
//!   cargo run --release -p sketch_gpu --bin gpu_proto -- [recording-folder] [--sizes 100,500,1000] [--repeats 3] [--out /tmp/gpuproto]

mod compare;
mod recording;
mod run;

use std::path::PathBuf;

use sketch_gpu::{request_device, DirtyRect, GpuBrushRenderer};

use compare::{diff_rect, write_side_by_side};
use recording::{load_take, Take};
use run::{run_cpu, run_gpu, union, EventTiming, StrokeRun};

const DEFAULT_RECORDING: &str = "test-brushes/_recordings/1798709587073";

struct Args {
    recording: PathBuf,
    sizes: Vec<f32>,
    repeats: usize,
    out: PathBuf,
}

/// One benchmark row: all measured repeats for one diameter.
struct Row {
    size: f32,
    dabs: usize,
    cpu_event: Vec<f64>,
    cpu_stroke: Vec<f64>,
    gpu_gen: Vec<f64>,
    gpu_submit: Vec<f64>,
    gpu_event: Vec<f64>,
    gpu_stroke: Vec<f64>,
    gen_total: Vec<f64>,
    diff: compare::PixelDiff,
    painted: Option<DirtyRect>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args { recording: PathBuf::from(DEFAULT_RECORDING), sizes: vec![100.0, 500.0, 1000.0], repeats: 3, out: PathBuf::from("/tmp/gpuproto") };
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--sizes" => args.sizes = iter.next().ok_or("--sizes needs a value")?.split(',').map(|v| v.trim().parse::<f32>().map_err(|e| e.to_string())).collect::<Result<_, _>>()?,
            "--repeats" => args.repeats = iter.next().ok_or("--repeats needs a value")?.parse().map_err(|e: std::num::ParseIntError| e.to_string())?,
            "--out" => args.out = PathBuf::from(iter.next().ok_or("--out needs a value")?),
            other => args.recording = PathBuf::from(other),
        }
    }
    if args.repeats == 0 {
        return Err("--repeats must be at least 1".into());
    }
    Ok(args)
}

/// Median and nearest-rank p95 and max of a sample set.
fn stats(values: &[f64]) -> (f64, f64, f64) {
    if values.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let at = |p: f64| sorted[((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len()) - 1];
    (at(0.5), at(0.95), *sorted.last().unwrap_or(&0.0))
}

fn fmt_stats(values: &[f64]) -> String {
    let (median, p95, max) = stats(values);
    format!("{median:.2} / {p95:.2} / {max:.2}")
}

/// Runs one diameter: a warm-up pass, then `repeats` measured passes on each path. Compares the first measured pass.
fn bench_size(take: &Take, size: f32, repeats: usize, renderer: &mut GpuBrushRenderer, out: &std::path::Path) -> Result<Row, String> {
    let sized: Vec<recording::StrokeInput> = take.strokes.iter().map(|stroke| clone_with_diameter(stroke, size)).collect();
    let mut row = Row { size, dabs: 0, cpu_event: vec![], cpu_stroke: vec![], gpu_gen: vec![], gpu_submit: vec![], gpu_event: vec![], gpu_stroke: vec![], gen_total: vec![], diff: Default::default(), painted: None };
    for pass in 0..=repeats {
        let measured = pass > 0;
        let mut cpu_pixels = Vec::new();
        let mut gpu_pixels = Vec::new();
        for (index, stroke) in sized.iter().enumerate() {
            let (cpu_run, cpu_display) = run_cpu(stroke, take.width, take.height);
            renderer.reset();
            let first = index == 0 && pass == 1;
            let (gpu_run, gpu_display) = run_gpu(stroke, renderer, first)?;
            if measured {
                record(&mut row, &cpu_run, &gpu_run);
                row.painted = union(row.painted, gpu_run.dirty);
            }
            if first {
                cpu_pixels = cpu_display;
                gpu_pixels = gpu_display.unwrap_or_default();
                row.dabs = gpu_run.dab_count;
            }
        }
        if pass == 1 {
            compare_images(&mut row, &cpu_pixels, &gpu_pixels, take, out, size)?;
        }
    }
    Ok(row)
}

fn record(row: &mut Row, cpu: &StrokeRun, gpu: &StrokeRun) {
    row.cpu_event.extend(cpu.events.iter().map(|e| e.cpu_ms));
    row.cpu_stroke.push(cpu.total_ms);
    row.gpu_gen.extend(gpu.events.iter().map(|e| e.cpu_ms));
    row.gpu_submit.extend(gpu.events.iter().map(|e| e.gpu_ms));
    row.gpu_event.extend(gpu.events.iter().map(|e: &EventTiming| e.cpu_ms + e.gpu_ms));
    row.gpu_stroke.push(gpu.total_ms);
    row.gen_total.push(gpu.events.iter().map(|e| e.cpu_ms).sum());
}

fn compare_images(row: &mut Row, cpu: &[u8], gpu: &[u8], take: &Take, out: &std::path::Path, size: f32) -> Result<(), String> {
    let rect = row.painted.unwrap_or(DirtyRect { x: 0, y: 0, w: 0, h: 0 });
    row.diff = diff_rect(cpu, gpu, take.width, rect);
    let path = out.join(format!("diameter_{}.png", size as u32));
    write_side_by_side(&path, cpu, gpu, take.width, rect)
}

fn clone_with_diameter(stroke: &recording::StrokeInput, size: f32) -> recording::StrokeInput {
    let mut config = stroke.config.clone();
    config.diameter = size;
    recording::StrokeInput { config, seed: stroke.seed, canvas_px_per_point: stroke.canvas_px_per_point, events: stroke.events.clone() }
}

fn print_table(rows: &[Row], device: &str) {
    println!("Device: {device}. Times in ms as median / p95 / max over all input events of all measured passes.");
    println!("| diameter | dabs | CPU event (paint+recomposite) | CPU stroke | GPU dab gen (CPU) | GPU submit+wait | GPU event (gen+gpu) | GPU stroke | dab gen per stroke | diff max | diff mean | % px differ |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|");
    for row in rows {
        println!(
            "| {} | {} | {} | {:.2} | {} | {} | {} | {:.2} | {:.2} | {} | {:.3} | {:.3}% |",
            row.size as u32,
            row.dabs,
            fmt_stats(&row.cpu_event),
            stats(&row.cpu_stroke).0,
            fmt_stats(&row.gpu_gen),
            fmt_stats(&row.gpu_submit),
            fmt_stats(&row.gpu_event),
            stats(&row.gpu_stroke).0,
            stats(&row.gen_total).0,
            row.diff.max_channel,
            row.diff.mean_channel,
            if row.diff.pixels == 0 { 0.0 } else { row.diff.differing_pixels as f64 * 100.0 / row.diff.pixels as f64 },
        );
    }
}

fn main() -> Result<(), String> {
    let args = parse_args()?;
    let take = load_take(&args.recording)?;
    std::fs::create_dir_all(&args.out).map_err(|error| error.to_string())?;
    let (device, queue, description) = request_device()?;
    let mut renderer = GpuBrushRenderer::new(device, queue, take.width, take.height);
    let mut rows = Vec::new();
    for &size in &args.sizes {
        let row = bench_size(&take, size, args.repeats, &mut renderer, &args.out)?;
        rows.push(row);
    }
    print_table(&rows, &description);
    Ok(())
}
