//! Checks the shared-device path: a renderer and a presenter on one device, with the layer uploaded from CPU bytes and the
//! display copied into the presenter's mips with no CPU copy. A test prints and returns early when the machine has no
//! GPU adapter, so CI without Metal skips it.

use sketch_gpu::{CanvasPresenter, GpuBrushRenderer, ViewUniform};

const W: u32 = 96;
const H: u32 = 64;

/// Straight RGBA test pattern with varied alpha, so the paper-over step is exercised.
fn pattern(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let alpha = if (x / 5 + y / 3) % 3 == 0 { 90 } else { 255 };
            out.extend_from_slice(&[(x * 255 / width) as u8, (y * 255 / height) as u8, ((x + y) % 256) as u8, alpha]);
        }
    }
    out
}

/// What the composite pass writes for the display: layer over opaque white paper, rounded as `paper_over` does.
fn expected_display(layer: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(layer.len());
    for px in layer.chunks_exact(4) {
        let a = u32::from(px[3]);
        for channel in 0..3 {
            let value = (u32::from(px[channel]) * a + 255 * (255 - a) + 127) / 255;
            out.push(value as u8);
        }
        out.push(255);
    }
    out
}

fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect()
}

fn renderer_and_presenter() -> Option<(GpuBrushRenderer, CanvasPresenter)> {
    let presenter = match CanvasPresenter::new_offscreen() {
        Ok(presenter) => presenter,
        Err(error) => {
            eprintln!("skipping shared device test: {error}");
            return None;
        }
    };
    let (device, queue) = presenter.shared_device();
    Some((GpuBrushRenderer::new(device, queue, W, H), presenter))
}

#[test]
fn uploaded_layer_reaches_the_display_exactly() {
    let Some((mut renderer, _presenter)) = renderer_and_presenter() else { return };
    let layer = pattern(W, H);
    renderer.upload_layer(&layer, W as usize * 4).expect("upload");
    let display = renderer.read_display();
    let expected = expected_display(&layer);
    assert_eq!(display, expected);
}

#[test]
fn copied_display_renders_the_same_pixels_at_100_percent() {
    let Some((mut renderer, mut presenter)) = renderer_and_presenter() else { return };
    let layer = pattern(W, H);
    renderer.upload_layer(&layer, W as usize * 4).expect("upload");
    presenter.ensure_canvas_size(W, H);
    presenter.copy_rect_from(renderer.display_texture(), [0, 0, W, H]).expect("copy");
    let view = ViewUniform::new([0.0, 0.0], [W as f32, H as f32], 0.0);
    let rendered = bgra_to_rgba(&presenter.render_offscreen(W, H, &view).expect("render"));
    assert_eq!(rendered, expected_display(&layer));
}

#[test]
fn partial_copy_refreshes_only_its_rect() {
    let Some((mut renderer, mut presenter)) = renderer_and_presenter() else { return };
    let layer = pattern(W, H);
    renderer.upload_layer(&layer, W as usize * 4).expect("upload");
    presenter.ensure_canvas_size(W, H);
    presenter.copy_rect_from(renderer.display_texture(), [0, 0, W, H]).expect("full copy");
    // Change the display under a 10x10 rect only, then copy just that rect.
    let mut changed = layer.clone();
    for y in 20..30 {
        for x in 30..40 {
            let index = (y * W as usize + x) * 4;
            changed[index..index + 4].copy_from_slice(&[0, 0, 0, 255]);
        }
    }
    renderer.upload_layer(&changed, W as usize * 4).expect("upload changed");
    presenter.copy_rect_from(renderer.display_texture(), [30, 20, 10, 10]).expect("rect copy");
    let view = ViewUniform::new([0.0, 0.0], [W as f32, H as f32], 0.0);
    let rendered = bgra_to_rgba(&presenter.render_offscreen(W, H, &view).expect("render"));
    assert_eq!(rendered, expected_display(&changed));
}

#[test]
fn bad_layer_uploads_return_errors() {
    let Some((mut renderer, _presenter)) = renderer_and_presenter() else { return };
    let layer = pattern(W, H);
    assert!(renderer.upload_layer(&layer, W as usize * 4 - 1).is_err(), "stride shorter than a row");
    assert!(renderer.upload_layer(&layer[..layer.len() - 1], W as usize * 4).is_err(), "buffer too short");
    assert!(renderer.upload_layer(&[], W as usize * 4).is_err(), "empty buffer");
}

#[test]
fn bad_copies_return_errors() {
    let Some((renderer, mut presenter)) = renderer_and_presenter() else { return };
    assert!(presenter.copy_rect_from(renderer.display_texture(), [0, 0, W, H]).is_err(), "no canvas yet");
    presenter.ensure_canvas_size(W, H);
    assert!(presenter.copy_rect_from(renderer.display_texture(), [0, 0, 0, H]).is_err(), "empty rect");
    assert!(presenter.copy_rect_from(renderer.display_texture(), [W - 1, 0, 2, H]).is_err(), "rect past the edge");
    presenter.ensure_canvas_size(W / 2, H);
    assert!(presenter.copy_rect_from(renderer.display_texture(), [0, 0, W / 2, H]).is_err(), "size mismatch");
}
