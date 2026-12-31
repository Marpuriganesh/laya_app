//! Offscreen checks of the stage 1 canvas presenter against CPU reference resamples. A test prints and returns early
//! when the machine has no GPU adapter, so CI without Metal skips it. Tolerances are per filter, not tuned to pass.

use sketch_gpu::{CanvasPresenter, ViewUniform};

const CANVAS_W: u32 = 240;
const CANVAS_H: u32 = 160;

/// Straight RGBA test pattern: a gradient, a fine hatch and varied alpha, so filtering errors show.
fn pattern(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let hatch = if (x + y) % 3 == 0 { 255 } else { 40 };
            let alpha = if (x / 7 + y / 5) % 4 == 0 { 128 } else { 255 };
            out.extend_from_slice(&[(x * 255 / width.max(2)) as u8, (y * 255 / height.max(2)) as u8, hatch, alpha]);
        }
    }
    out
}

fn presenter() -> Option<CanvasPresenter> {
    match CanvasPresenter::new_offscreen() {
        Ok(presenter) => Some(presenter),
        Err(error) => {
            eprintln!("skipping GPU canvas test: {error}");
            None
        }
    }
}

/// Converts the presenter's BGRA readback to RGBA.
fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect()
}

fn max_diff(a: &[u8], b: &[u8]) -> u8 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
}

/// Mean of a `k` x `k` block at (bx, by), per channel, with rounding. CG's area average for an integer downscale.
fn box_reference(src: &[u8], src_w: u32, k: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((dst_w * dst_h * 4) as usize);
    for by in 0..dst_h {
        for bx in 0..dst_w {
            for c in 0..4 {
                let mut sum = 0u32;
                for dy in 0..k {
                    for dx in 0..k {
                        let index = (((by * k + dy) * src_w + bx * k + dx) * 4) as usize + c;
                        sum += u32::from(src[index]);
                    }
                }
                out.push(((sum + (k * k) / 2) / (k * k)) as u8);
            }
        }
    }
    out
}

/// Bilinear upscale with pixel-centre alignment and clamped edges. The reference for zoom-in.
fn bilinear_reference(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((dst_w * dst_h * 4) as usize);
    let sx_scale = src_w as f32 / dst_w as f32;
    let sy_scale = src_h as f32 / dst_h as f32;
    for y in 0..dst_h {
        for x in 0..dst_w {
            let fx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, (src_w - 1) as f32);
            let fy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, (src_h - 1) as f32);
            let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
            let (x1, y1) = ((x0 + 1).min(src_w - 1), (y0 + 1).min(src_h - 1));
            let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
            for c in 0..4 {
                let at = |xx: u32, yy: u32| f32::from(src[((yy * src_w + xx) * 4) as usize + c]);
                let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
                let bottom = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
                out.push((top * (1.0 - ty) + bottom * ty).round() as u8);
            }
        }
    }
    out
}

/// Renders the whole canvas fitted into a `dst_w` x `dst_h` view (no radius).
fn render_fit(presenter: &mut CanvasPresenter, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let view = ViewUniform::new([0.0, 0.0], [dst_w as f32, dst_h as f32], 0.0);
    bgra_to_rgba(&presenter.render_offscreen(dst_w, dst_h, &view).expect("render"))
}

fn uploaded(presenter: &mut CanvasPresenter, pixels: &[u8]) {
    presenter.ensure_canvas_size(CANVAS_W, CANVAS_H);
    presenter.upload_rect(pixels, CANVAS_W as usize * 4, [0, 0, CANVAS_W, CANVAS_H]).expect("upload");
}

#[test]
fn hundred_percent_is_an_exact_copy() {
    let Some(mut presenter) = presenter() else { return };
    let source = pattern(CANVAS_W, CANVAS_H);
    uploaded(&mut presenter, &source);
    let rendered = render_fit(&mut presenter, CANVAS_W, CANVAS_H);
    assert_eq!(max_diff(&rendered, &source), 0);
}

#[test]
fn fifty_percent_matches_box_average() {
    let Some(mut presenter) = presenter() else { return };
    let source = pattern(CANVAS_W, CANVAS_H);
    uploaded(&mut presenter, &source);
    let rendered = render_fit(&mut presenter, CANVAS_W / 2, CANVAS_H / 2);
    let reference = box_reference(&source, CANVAS_W, 2, CANVAS_W / 2, CANVAS_H / 2);
    assert!(max_diff(&rendered, &reference) <= 1, "50%: max diff {}", max_diff(&rendered, &reference));
}

#[test]
fn twenty_five_percent_matches_box_average() {
    let Some(mut presenter) = presenter() else { return };
    let source = pattern(CANVAS_W, CANVAS_H);
    uploaded(&mut presenter, &source);
    let rendered = render_fit(&mut presenter, CANVAS_W / 4, CANVAS_H / 4);
    let reference = box_reference(&source, CANVAS_W, 4, CANVAS_W / 4, CANVAS_H / 4);
    assert!(max_diff(&rendered, &reference) <= 4, "25%: max diff {}", max_diff(&rendered, &reference));
}

#[test]
fn ten_percent_matches_area_average_within_bound() {
    let Some(mut presenter) = presenter() else { return };
    let source = pattern(CANVAS_W, CANVAS_H);
    uploaded(&mut presenter, &source);
    // 240 / 10 = 24 and 160 / 10 = 16. Trilinear mixes mip 3 and mip 4 here, so this is not an exact box.
    let rendered = render_fit(&mut presenter, 24, 16);
    let reference = box_reference(&source, CANVAS_W, 10, 24, 16);
    let diff = max_diff(&rendered, &reference);
    eprintln!("10% max diff vs 10x10 box: {diff}/255");
    assert!(diff <= 8, "10%: max diff {diff}");
}

#[test]
fn four_hundred_percent_matches_bilinear() {
    let Some(mut presenter) = presenter() else { return };
    let source = pattern(CANVAS_W, CANVAS_H);
    uploaded(&mut presenter, &source);
    let rendered = render_fit(&mut presenter, CANVAS_W * 4, CANVAS_H * 4);
    let reference = bilinear_reference(&source, CANVAS_W, CANVAS_H, CANVAS_W * 4, CANVAS_H * 4);
    assert!(max_diff(&rendered, &reference) <= 4, "400%: max diff {}", max_diff(&rendered, &reference));
}

#[test]
fn partly_visible_artboard_maps_the_visible_window() {
    let Some(mut presenter) = presenter() else { return };
    let source = pattern(CANVAS_W, CANVAS_H);
    uploaded(&mut presenter, &source);
    // Artboard starts 16 px left and 8 px above the view, at 100%. View pixel (x, y) shows canvas (x + 16, y + 8).
    let view = ViewUniform::new([-16.0, -8.0], [CANVAS_W as f32, CANVAS_H as f32], 0.0);
    let rendered = bgra_to_rgba(&presenter.render_offscreen(64, 48, &view).expect("render"));
    let mut expected = Vec::new();
    for y in 0..48usize {
        for x in 0..64usize {
            let at = ((y + 8) * CANVAS_W as usize + x + 16) * 4;
            expected.extend_from_slice(&source[at..at + 4]);
        }
    }
    assert_eq!(max_diff(&rendered, &expected), 0);
}

#[test]
fn view_outside_the_artboard_is_transparent() {
    let Some(mut presenter) = presenter() else { return };
    uploaded(&mut presenter, &pattern(CANVAS_W, CANVAS_H));
    let view = ViewUniform::new([100.0, 0.0], [CANVAS_W as f32, CANVAS_H as f32], 0.0);
    let rendered = bgra_to_rgba(&presenter.render_offscreen(64, 48, &view).expect("render"));
    // Columns 0..100 are left of the artboard, so the whole 64 px wide view is transparent.
    assert!(rendered.chunks_exact(4).all(|p| p[3] == 0));
}

#[test]
fn rounded_corner_clears_the_corner_pixel_only() {
    let Some(mut presenter) = presenter() else { return };
    let source = pattern(CANVAS_W, CANVAS_H);
    uploaded(&mut presenter, &source);
    let view = ViewUniform::new([0.0, 0.0], [CANVAS_W as f32, CANVAS_H as f32], 8.0);
    let rendered = bgra_to_rgba(&presenter.render_offscreen(CANVAS_W, CANVAS_H, &view).expect("render"));
    let alpha_at = |x: u32, y: u32| rendered[((y * CANVAS_W + x) * 4 + 3) as usize];
    assert_eq!(alpha_at(0, 0), 0, "corner pixel must be clipped");
    let centre = ((120 * CANVAS_W + 120) * 4 + 3) as usize;
    assert_eq!(rendered[centre], source[centre], "centre keeps the canvas alpha");
}

#[test]
fn dirty_upload_refreshes_only_its_area_and_the_mips_above_it() {
    let Some(mut presenter) = presenter() else { return };
    let mut source = pattern(CANVAS_W, CANVAS_H);
    uploaded(&mut presenter, &source);
    // Change a 40x30 area at (37, 21), an odd offset, and upload only that rect.
    let (rx, ry, rw, rh) = (37u32, 21u32, 40u32, 30u32);
    for y in ry..ry + rh {
        for x in rx..rx + rw {
            let at = ((y * CANVAS_W + x) * 4) as usize;
            let inverted = 255 - source[at];
            source[at..at + 4].copy_from_slice(&[inverted, 10, 200, 255]);
        }
    }
    let stride = CANVAS_W as usize * 4;
    presenter.upload_rect(&source, stride, [rx, ry, rw, rh]).expect("dirty upload");
    // 25% reads mip 2, two levels above the upload, so this checks the mip updates propagate.
    let rendered = render_fit(&mut presenter, CANVAS_W / 4, CANVAS_H / 4);
    let reference = box_reference(&source, CANVAS_W, 4, CANVAS_W / 4, CANVAS_H / 4);
    assert!(max_diff(&rendered, &reference) <= 4, "dirty mips: max diff {}", max_diff(&rendered, &reference));
}

#[test]
fn upload_honours_a_padded_stride() {
    let Some(mut presenter) = presenter() else { return };
    let stride = CANVAS_W as usize * 4 + 64;
    let mut padded = vec![0u8; stride * CANVAS_H as usize];
    let source = pattern(CANVAS_W, CANVAS_H);
    for y in 0..CANVAS_H as usize {
        let row = &source[y * CANVAS_W as usize * 4..(y + 1) * CANVAS_W as usize * 4];
        padded[y * stride..y * stride + row.len()].copy_from_slice(row);
    }
    presenter.ensure_canvas_size(CANVAS_W, CANVAS_H);
    presenter.upload_rect(&padded, stride, [0, 0, CANVAS_W, CANVAS_H]).expect("upload");
    assert_eq!(max_diff(&render_fit(&mut presenter, CANVAS_W, CANVAS_H), &source), 0);
}

#[test]
fn bad_uploads_return_errors_instead_of_panicking() {
    let Some(mut presenter) = presenter() else { return };
    let source = pattern(CANVAS_W, CANVAS_H);
    let stride = CANVAS_W as usize * 4;
    assert!(presenter.upload_rect(&source, stride, [0, 0, 1, 1]).is_err(), "no canvas yet");
    presenter.ensure_canvas_size(CANVAS_W, CANVAS_H);
    assert!(presenter.upload_rect(&source, stride, [0, 0, 0, 4]).is_err(), "zero width");
    assert!(presenter.upload_rect(&source, stride, [CANVAS_W - 1, 0, 2, 1]).is_err(), "past right edge");
    assert!(presenter.upload_rect(&source[..stride], stride, [0, 0, 4, 4]).is_err(), "short buffer");
    assert!(presenter.upload_rect(&source, stride - 4, [0, 0, 4, 4]).is_err(), "stride below row size");
}

#[test]
fn memory_accounting_matches_the_mip_chain() {
    let Some(mut presenter) = presenter() else { return };
    assert_eq!(presenter.canvas_bytes(), 0);
    presenter.ensure_canvas_size(2480, 3508);
    // Full 2480x3508 RGBA8 plus its mips is about 4/3 of the base level.
    let base = 2480u64 * 3508 * 4;
    let bytes = presenter.canvas_bytes();
    assert!(bytes > base && bytes < base * 4 / 3 + 4096, "mip bytes {bytes} vs base {base}");
}
