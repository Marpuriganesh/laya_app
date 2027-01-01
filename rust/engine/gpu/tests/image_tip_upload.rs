//! Image tip upload: a tip the device cannot hold is refused before the stroke changes anything, and a tip at the
//! limit is accepted. Needs a wgpu adapter; panics with the reason when there is none.

use sketch_core::brush::tip::PredefinedTipData;
use sketch_gpu::{request_device, GpuBrushRenderer, StrokeSettings};

fn renderer() -> GpuBrushRenderer {
    let (device, queue, _) = request_device().expect("a GPU adapter is required for the image tip test");
    GpuBrushRenderer::new(device, queue, 64, 64)
}

fn strip(width: u32, height: u32) -> PredefinedTipData {
    PredefinedTipData { width, height, mask: vec![255; (width * height) as usize], color_data: None }
}

#[test]
fn a_tip_wider_than_the_device_limit_is_refused_and_leaves_the_renderer_usable() {
    let mut renderer = renderer();
    let max = renderer.device().limits().max_texture_dimension_2d;
    let too_wide = strip(max + 1, 1);
    let refused = renderer.begin_stroke(&StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: 1.0, color: [0, 0, 0, 255], texture: None, image_tip: Some(&too_wide) });
    let message = refused.expect_err("a tip over the texture limit is refused");
    assert!(message.contains("runs on CPU"), "{message}");
    // The refusal changed nothing: a stroke without an image tip still begins and paints.
    renderer.begin_stroke(&StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: 1.0, color: [0, 0, 0, 255], texture: None, image_tip: None }).expect("a stroke without an image tip");
}

#[test]
fn a_tip_at_the_device_limit_is_accepted() {
    let mut renderer = renderer();
    let max = renderer.device().limits().max_texture_dimension_2d;
    // A single row at the limit: big enough to test the boundary, small enough (max bytes) to be cheap.
    let at_limit = strip(max, 1);
    renderer.begin_stroke(&StrokeSettings { alpha_locked: false, painting: sketch_core::brush::PaintingMode::Wash, erase: false, blend_mode: sketch_core::brush::ColorBlendMode::Normal, opacity: 1.0, color: [0, 0, 0, 255], texture: None, image_tip: Some(&at_limit) }).expect("a tip at the limit is accepted");
}
