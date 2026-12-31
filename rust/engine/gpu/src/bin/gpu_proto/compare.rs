//! Pixel diff between the CPU and GPU displays, and the PNG side-by-sides.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use sketch_gpu::DirtyRect;

/// Diff over a rectangle. Channels are u8 RGBA.
#[derive(Debug, Clone, Copy, Default)]
pub struct PixelDiff {
    pub pixels: usize,
    pub differing_pixels: usize,
    pub max_channel: u8,
    pub mean_channel: f64,
}

/// Compares the two canvases inside `rect` (canvas `width` wide, RGBA8).
pub fn diff_rect(cpu: &[u8], gpu: &[u8], width: u32, rect: DirtyRect) -> PixelDiff {
    let mut diff = PixelDiff::default();
    let mut total_abs: u64 = 0;
    for y in rect.y..rect.y + rect.h {
        for x in rect.x..rect.x + rect.w {
            let index = (y as usize * width as usize + x as usize) * 4;
            let mut pixel_differs = false;
            for channel in 0..4 {
                let delta = cpu[index + channel].abs_diff(gpu[index + channel]);
                diff.max_channel = diff.max_channel.max(delta);
                total_abs += delta as u64;
                pixel_differs |= delta != 0;
            }
            diff.pixels += 1;
            diff.differing_pixels += pixel_differs as usize;
        }
    }
    diff.mean_channel = if diff.pixels == 0 { 0.0 } else { total_abs as f64 / (diff.pixels * 4) as f64 };
    diff
}

/// Writes `cpu | gpu | diff` side by side for `rect`. The diff panel is inverted and amplified so small errors show.
pub fn write_side_by_side(path: &Path, cpu: &[u8], gpu: &[u8], width: u32, rect: DirtyRect) -> Result<(), String> {
    let panel_w = rect.w as usize;
    let out_w = panel_w * 3;
    let mut out = vec![255u8; out_w * rect.h as usize * 4];
    for row in 0..rect.h as usize {
        for col in 0..panel_w {
            let source = ((rect.y as usize + row) * width as usize + rect.x as usize + col) * 4;
            let target = (row * out_w + col) * 4;
            out[target..target + 4].copy_from_slice(&cpu[source..source + 4]);
            out[(row * out_w + panel_w + col) * 4..][..4].copy_from_slice(&gpu[source..source + 4]);
            let max_delta = (0..3).map(|c| cpu[source + c].abs_diff(gpu[source + c])).max().unwrap_or(0);
            let shade = 255 - (max_delta as u32 * 40).min(255) as u8;
            out[(row * out_w + 2 * panel_w + col) * 4..][..4].copy_from_slice(&[shade, shade, shade, 255]);
        }
    }
    write_png(path, &out, out_w as u32, rect.h)
}

fn write_png(path: &Path, rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
    let file = File::create(path).map_err(|error| format!("cannot create {}: {error}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer.write_image_data(rgba).map_err(|error| error.to_string())
}
