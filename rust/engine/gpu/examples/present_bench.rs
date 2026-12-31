//! Offscreen timing and memory for the stage 1 canvas presenter. Not part of the app.
//! Run: cargo run --release --manifest-path rust/engine/gpu/Cargo.toml --example present_bench
//!
//! CPU times are wall time of the encode and submit calls, which is what the main thread waits for. GPU completion is
//! measured separately with one poll at the end, so it is never mixed into the per-call numbers.

use sketch_gpu::present::{mip_extent, mip_level_count};
use sketch_gpu::{CanvasPresenter, ViewUniform};
use std::time::Instant;

const CANVAS_W: u32 = 2480;
const CANVAS_H: u32 = 3508;
const ITERATIONS: u32 = 200;

fn main() {
    let mut presenter = match CanvasPresenter::new_offscreen() {
        Ok(presenter) => presenter,
        Err(error) => {
            eprintln!("no GPU: {error}");
            return;
        }
    };
    println!("adapter: {}", presenter.adapter_name);
    let stride = CANVAS_W as usize * 4;
    let pixels: Vec<u8> = (0..stride * CANVAS_H as usize).map(|i| (i % 251) as u8).collect();

    presenter.ensure_canvas_size(CANVAS_W, CANVAS_H);
    let full_start = Instant::now();
    presenter.upload_rect(&pixels, stride, [0, 0, CANVAS_W, CANVAS_H]).expect("full upload");
    let full_cpu = full_start.elapsed();
    wait_gpu(&presenter);
    println!("full canvas upload ({CANVAS_W}x{CANVAS_H}): CPU {:.2} ms, GPU done {:.2} ms", ms(full_cpu), ms(full_start.elapsed()));

    println!("\nupload per dab event (dirty rect, mips included), {ITERATIONS} calls each:");
    for side in [64u32, 256, 1000] {
        let rect = [1000, 1000, side, side];
        let start = Instant::now();
        for _ in 0..ITERATIONS {
            presenter.upload_rect(&pixels, stride, rect).expect("dab upload");
        }
        let cpu_per_call = ms(start.elapsed()) / ITERATIONS as f64;
        wait_gpu(&presenter);
        println!("  {side:>4} px square: CPU {cpu_per_call:.3} ms per call");
    }

    println!("\npan/zoom step (present into a 1000x1000 target, artboard fitted at each zoom), {ITERATIONS} steps each:");
    for zoom in [0.10f32, 0.25, 0.50, 1.0, 4.0] {
        let (view_w, view_h) = ((CANVAS_W as f32 * zoom).min(1000.0), (CANVAS_H as f32 * zoom).min(1000.0));
        let view = ViewUniform::new([0.0, 0.0], [CANVAS_W as f32 * zoom, CANVAS_H as f32 * zoom], 2.0 * zoom.max(1.0));
        let start = Instant::now();
        for _ in 0..ITERATIONS {
            let target = presenter.draw_to_texture(view_w as u32, view_h as u32, &view).expect("draw");
            drop(target);
        }
        let cpu_per_step = ms(start.elapsed()) / ITERATIONS as f64;
        wait_gpu(&presenter);
        println!("  zoom {:>4.0}%: CPU {cpu_per_step:.3} ms per step", zoom * 100.0);
    }

    println!("\nold path per dab (CG): copy of the same dirty rect into a fresh malloc'd buffer, as copy_display_rect does:");
    let source = &pixels;
    for side in [64usize, 256, 1000] {
        let start = Instant::now();
        for _ in 0..ITERATIONS {
            let mut out = vec![0u8; side * side * 4];
            for row in 0..side {
                let from = (1000 + row) * stride + 1000 * 4;
                out[row * side * 4..(row + 1) * side * 4].copy_from_slice(&source[from..from + side * 4]);
            }
            std::hint::black_box(&out);
        }
        println!("  {side:>4} px square: CPU {:.3} ms per copy", ms(start.elapsed()) / ITERATIONS as f64);
    }

    println!("\nmemory (bytes):");
    let cpu_display = u64::from(CANVAS_W) * u64::from(CANVAS_H) * 4;
    println!("  CPU display_framebuffer (both before and after): {} MB", cpu_display / 1_000_000);
    println!("  GPU canvas mip chain ({} levels): {} MB", mip_level_count(CANVAS_W, CANVAS_H), presenter.canvas_bytes() / 1_000_000);
    let mut levels = Vec::new();
    for level in 0..mip_level_count(CANVAS_W, CANVAS_H) {
        let (w, h) = mip_extent(CANVAS_W, CANVAS_H, level);
        levels.push(format!("{w}x{h}"));
    }
    println!("  mip sizes: {}", levels.join(", "));
    let view_1000 = 1000u64 * 1000 * 4;
    println!("  swapchain per drawable at 1000x1000 px: {} KB (CAMetalLayer keeps up to 3)", view_1000 / 1000);
    println!("  old path per frame: one malloc'd copy of the dirty rect, freed after the draw (1000x1000 rect = {} KB)", view_1000 / 1000);
}

fn ms(duration: std::time::Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Blocks until queued GPU work finishes. Used between timed sections, never inside one.
fn wait_gpu(presenter: &CanvasPresenter) {
    let _ = presenter.wait_for_gpu();
}
