//! Writes the one-surface scene (backdrop, paper shadow, paper, canvas, cursor) to PNG, rendered offscreen, so the look can be
//! checked without screen recording. Run from the repo root:
//!   cargo run --manifest-path rust/engine/gpu/Cargo.toml --example onesurface_png
//! Output: /tmp/laya_onesurface/light.png, dark.png (ring cursor), light_outline.png (tip outline cursor).

use sketch_gpu::cursor::{CursorFrame, CursorShape};
use sketch_gpu::{CanvasPresenter, SceneFrame, SceneLayout};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::Arc;

const OUT_DIR: &str = "/tmp/laya_onesurface";
/// Window 400 x 300 pt at 2x. The artboard sits 40 pt in from the left and bottom, 320 x 220 pt.
const VIEW_PT: [f32; 2] = [400.0, 300.0];
const SCALE: f32 = 2.0;
const ARTBOARD_PT: [f32; 4] = [40.0, 40.0, 320.0, 220.0];

/// A white canvas with a blue stroke and a soft grey blob, so the paper, canvas edge and shadow are all visible.
fn sample_canvas(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = vec![255u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let (fx, fy) = (x as f32, y as f32);
            let stroke = ((fx - fy * 0.6 - 120.0).abs() < 6.0) && x > 60 && x < width - 60;
            let blob_d = ((fx - 430.0).powi(2) + (fy - 200.0).powi(2)).sqrt();
            let at = ((y * width + x) * 4) as usize;
            if stroke {
                pixels[at..at + 4].copy_from_slice(&[40, 90, 200, 255]);
            } else if blob_d < 70.0 {
                let shade = (200.0 + blob_d * 0.8).min(255.0) as u8;
                pixels[at..at + 4].copy_from_slice(&[shade, shade, 255, 255]);
            }
        }
    }
    pixels
}

fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect()
}

fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let file = File::create(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer.write_image_data(rgba).map_err(|error| error.to_string())
}

/// Tip outline: an ellipse-ish 12-gon, 30 canvas px across. The canvas is 2 canvas px per point (0.5 pt each).
fn outline_points() -> Arc<[(f32, f32)]> {
    (0..12)
        .map(|i| {
            let angle = std::f32::consts::TAU * i as f32 / 12.0;
            (angle.cos() * 15.0, angle.sin() * 9.0)
        })
        .collect::<Vec<_>>()
        .into()
}

fn frame(dark: bool, cursor: CursorShape) -> SceneFrame {
    let layout = SceneLayout::from_points(VIEW_PT, SCALE, ARTBOARD_PT, dark);
    // Cursor at window point (200, 140), over the artboard's middle.
    let centre_px = layout.point_px([200.0, 140.0]);
    SceneFrame { layout, cursor: Some(CursorFrame { centre_px, px_per_pt: SCALE, shape: cursor }) }
}

fn render_to(presenter: &mut CanvasPresenter, name: &str, scene: &SceneFrame) -> Result<(), String> {
    let canvas_px = scene.layout.canvas_view().size_px.map(|side| side as u32);
    let (width, height) = (canvas_px[0], canvas_px[1]);
    let pixels = sample_canvas(width, height);
    presenter.ensure_canvas_size(width, height);
    presenter.upload_rect(&pixels, width as usize * 4, [0, 0, width, height])?;
    let [surface_w, surface_h] = scene.layout.surface_px;
    let bgra = presenter.render_scene_offscreen(scene)?;
    let path = Path::new(OUT_DIR).join(name);
    write_png(&path, surface_w, surface_h, &bgra_to_rgba(&bgra))?;
    println!("wrote {}", path.display());
    Ok(())
}

fn main() -> Result<(), String> {
    std::fs::create_dir_all(OUT_DIR).map_err(|error| error.to_string())?;
    let mut presenter = CanvasPresenter::new_offscreen()?;
    render_to(&mut presenter, "light.png", &frame(false, CursorShape::Ring { radius_pt: 18.0 }))?;
    render_to(&mut presenter, "dark.png", &frame(true, CursorShape::Ring { radius_pt: 18.0 }))?;
    render_to(&mut presenter, "light_outline.png", &frame(false, CursorShape::Outline { points: outline_points(), angle: 0.5, pt_per_canvas_px: 0.5 }))?;
    Ok(())
}
