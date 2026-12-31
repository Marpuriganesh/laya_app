//! GPU brush prototype benchmark. For each brush diameter, replays a recording on the CPU core (app
//! path) and on the GPU (core geometry-only dab list + wgpu), per input event and per 8 ms frame, then prints
//! timings, the pixel diff against the CPU per-event image, and writes PNGs.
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
use run::{run_cpu, run_gpu, union, Batching, StepTiming, StrokeRun};

const DEFAULT_RECORDING: &str = "test-brushes/_recordings/1798709587073";

struct Args {
    recording: PathBuf,
    sizes: Vec<f32>,
    repeats: usize,
    out: PathBuf,
}

/// Timings of one path over all measured passes.
#[derive(Default)]
struct Series {
    /// Per step: CPU time plus GPU submit (CPU path: paint and recomposite).
    step_ms: Vec<f64>,
    /// Per step: CPU time only (GPU path: dab list generation).
    gen_ms: Vec<f64>,
    /// Per step: submit and wait (GPU path only).
    submit_ms: Vec<f64>,
    /// Whole stroke, begin through finish.
    stroke_ms: Vec<f64>,
    /// Steps per stroke (events, or frames when batched).
    steps: usize,
}

/// One benchmark row: all measured repeats for one diameter.
struct Row {
    size: f32,
    dabs: usize,
    cpu_event: Series,
    gpu_event: Series,
    cpu_frame: Series,
    gpu_frame: Series,
    /// Pixel diffs against the CPU per-event image (first stroke, first measured pass).
    gpu_event_diff: compare::PixelDiff,
    gpu_frame_diff: compare::PixelDiff,
    cpu_frame_diff: compare::PixelDiff,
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

/// Everything one measured pass produced for one stroke.
struct PassOutput {
    cpu_event: (StrokeRun, Vec<u8>),
    gpu_event: (StrokeRun, Vec<u8>),
    cpu_frame: (StrokeRun, Vec<u8>),
    gpu_frame: (StrokeRun, Vec<u8>),
}

/// Runs the four variants on one stroke. Only `readback` keeps the GPU pixels (CPU always returns them).
fn run_variants(stroke: &recording::StrokeInput, take: &Take, renderer: &mut GpuBrushRenderer, readback: bool) -> Result<PassOutput, String> {
    let cpu_event = run_cpu(stroke, take.width, take.height, Batching::PerEvent);
    renderer.reset();
    let gpu_event = run_gpu(stroke, renderer, readback, Batching::PerEvent, true)?;
    let cpu_frame = run_cpu(stroke, take.width, take.height, Batching::Frame);
    renderer.reset();
    let gpu_frame = run_gpu(stroke, renderer, readback, Batching::Frame, true)?;
    Ok(PassOutput {
        cpu_event,
        gpu_event: (gpu_event.0, gpu_event.1.unwrap_or_default()),
        cpu_frame,
        gpu_frame: (gpu_frame.0, gpu_frame.1.unwrap_or_default()),
    })
}

/// Runs one diameter: a warm-up pass, then `repeats` measured passes on each path. Compares the first measured pass.
fn bench_size(take: &Take, size: f32, repeats: usize, renderer: &mut GpuBrushRenderer, out: &std::path::Path) -> Result<Row, String> {
    let sized: Vec<recording::StrokeInput> = take.strokes.iter().map(|stroke| clone_with_diameter(stroke, size)).collect();
    let mut row = Row {
        size,
        dabs: 0,
        cpu_event: Series::default(),
        gpu_event: Series::default(),
        cpu_frame: Series::default(),
        gpu_frame: Series::default(),
        gpu_event_diff: Default::default(),
        gpu_frame_diff: Default::default(),
        cpu_frame_diff: Default::default(),
        painted: None,
    };
    for pass in 0..=repeats {
        let measured = pass > 0;
        let mut first_images = None;
        for (index, stroke) in sized.iter().enumerate() {
            let first = index == 0 && pass == 1;
            let output = run_variants(stroke, take, renderer, first)?;
            check_dab_counts(&output, size)?;
            if measured {
                record(&mut row, &output);
                row.painted = union(row.painted, output.gpu_event.0.dirty);
                row.painted = union(row.painted, output.gpu_frame.0.dirty);
            }
            if first {
                row.dabs = output.cpu_event.0.dab_count;
                first_images = Some(output);
            }
        }
        if let (1, Some(images)) = (pass, first_images) {
            compare_images(&mut row, &images, take, out, size)?;
        }
    }
    Ok(row)
}

/// The GPU must draw exactly the dabs the CPU logged, so the same dab count on every path.
fn check_dab_counts(output: &PassOutput, size: f32) -> Result<(), String> {
    let counts = [output.cpu_event.0.dab_count, output.gpu_event.0.dab_count, output.cpu_frame.0.dab_count, output.gpu_frame.0.dab_count];
    if counts.iter().any(|count| *count != counts[0]) {
        return Err(format!("diameter {size}: dab counts differ across paths: {counts:?}"));
    }
    Ok(())
}

fn record_series(series: &mut Series, run: &StrokeRun) {
    series.step_ms.extend(run.steps.iter().map(|s: &StepTiming| s.cpu_ms + s.gpu_ms));
    series.gen_ms.extend(run.steps.iter().map(|s| s.cpu_ms));
    series.submit_ms.extend(run.steps.iter().map(|s| s.gpu_ms));
    series.stroke_ms.push(run.total_ms);
    series.steps = run.steps.len();
}

fn record(row: &mut Row, output: &PassOutput) {
    record_series(&mut row.cpu_event, &output.cpu_event.0);
    record_series(&mut row.gpu_event, &output.gpu_event.0);
    record_series(&mut row.cpu_frame, &output.cpu_frame.0);
    record_series(&mut row.gpu_frame, &output.gpu_frame.0);
}

fn compare_images(row: &mut Row, output: &PassOutput, take: &Take, out: &std::path::Path, size: f32) -> Result<(), String> {
    let rect = row.painted.unwrap_or(DirtyRect { x: 0, y: 0, w: 0, h: 0 });
    let reference = &output.cpu_event.1;
    row.gpu_event_diff = diff_rect(reference, &output.gpu_event.1, take.width, rect);
    row.gpu_frame_diff = diff_rect(reference, &output.gpu_frame.1, take.width, rect);
    row.cpu_frame_diff = diff_rect(reference, &output.cpu_frame.1, take.width, rect);
    let path = out.join(format!("diameter_{}.png", size as u32));
    write_side_by_side(&path, reference, &output.gpu_event.1, take.width, rect)
}

fn clone_with_diameter(stroke: &recording::StrokeInput, size: f32) -> recording::StrokeInput {
    let mut config = stroke.config.clone();
    config.diameter = size;
    recording::StrokeInput { config, seed: stroke.seed, canvas_px_per_point: stroke.canvas_px_per_point, events: stroke.events.clone() }
}

fn diff_cell(diff: &compare::PixelDiff) -> String {
    let percent = if diff.pixels == 0 { 0.0 } else { diff.differing_pixels as f64 * 100.0 / diff.pixels as f64 };
    format!("{} | {:.3} | {:.3}%", diff.max_channel, diff.mean_channel, percent)
}

fn print_tables(rows: &[Row], device: &str) {
    println!("Device: {device}. Times in ms as median / p95 / max over all steps of all measured passes. Diffs vs CPU per-event.");
    println!();
    println!("Per input event (one step per event, as the app today):");
    println!("| diameter | dabs | CPU event (paint+recomposite) | CPU stroke | GPU geometry dab gen | GPU submit+wait | GPU event (gen+gpu) | GPU stroke | diff max | diff mean | % px differ |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|");
    for row in rows {
        println!(
            "| {} | {} | {} | {:.2} | {} | {} | {} | {:.2} | {} |",
            row.size as u32,
            row.dabs,
            fmt_stats(&row.cpu_event.step_ms),
            stats(&row.cpu_event.stroke_ms).0,
            fmt_stats(&row.gpu_event.gen_ms),
            fmt_stats(&row.gpu_event.submit_ms),
            fmt_stats(&row.gpu_event.step_ms),
            stats(&row.gpu_event.stroke_ms).0,
            diff_cell(&row.gpu_event_diff),
        );
    }
    println!();
    println!("Batched per 8 ms frame (one step per frame: all its events, then one GPU submit / one CPU recomposite):");
    println!("| diameter | frames | CPU frame | CPU stroke | GPU geometry dab gen | GPU submit+wait | GPU frame (gen+gpu) | GPU stroke | diff max | diff mean | % px differ | CPU frame vs CPU event max diff |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|");
    for row in rows {
        println!(
            "| {} | {} | {} | {:.2} | {} | {} | {} | {:.2} | {} | {} |",
            row.size as u32,
            row.gpu_frame.steps,
            fmt_stats(&row.cpu_frame.step_ms),
            stats(&row.cpu_frame.stroke_ms).0,
            fmt_stats(&row.gpu_frame.gen_ms),
            fmt_stats(&row.gpu_frame.submit_ms),
            fmt_stats(&row.gpu_frame.step_ms),
            stats(&row.gpu_frame.stroke_ms).0,
            diff_cell(&row.gpu_frame_diff),
            row.cpu_frame_diff.max_channel,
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
    print_tables(&rows, &description);
    Ok(())
}
