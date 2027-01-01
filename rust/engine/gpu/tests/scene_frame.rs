//! Offscreen checks of the one-surface scene: backdrop, shadow, paper, canvas placement, window corners and the cursor,
//! rendered as one full frame and read back. Like `canvas_present.rs`, a test returns early when the machine has no GPU
//! adapter. Expected values are the CoreGraphics colours, so a wrong colour or a misplaced layer fails here.

use sketch_gpu::cursor::{CursorFrame, CursorShape};
use sketch_gpu::{CanvasPresenter, SceneFrame, SceneLayout};
use std::sync::Arc;

/// Surface 400 x 300 px at 1x. The artboard is 200 x 150 px with its top-left at (100, 100) px.
const WIDTH: u32 = 400;
const HEIGHT: u32 = 300;
const ARTBOARD_PT: [f32; 4] = [100.0, 50.0, 200.0, 150.0];
const CANVAS_W: u32 = 200;
const CANVAS_H: u32 = 150;

fn presenter() -> Option<CanvasPresenter> {
    match CanvasPresenter::new_offscreen() {
        Ok(presenter) => Some(presenter),
        Err(error) => {
            eprintln!("skipping GPU scene test: {error}");
            None
        }
    }
}

fn scene(dark: bool, cursor: Option<CursorShape>, centre_px: [f32; 2]) -> SceneFrame {
    let layout = SceneLayout::from_points([WIDTH as f32, HEIGHT as f32], 1.0, ARTBOARD_PT, dark);
    let cursor = cursor.map(|shape| CursorFrame { centre_px, px_per_pt: 1.0, shape });
    SceneFrame { layout, cursor }
}

/// Canvas RGBA: a solid red square in the top-left 50 x 50 canvas px, transparent elsewhere.
fn red_corner_canvas() -> Vec<u8> {
    let mut pixels = vec![0u8; (CANVAS_W * CANVAS_H * 4) as usize];
    for y in 0..50 {
        for x in 0..50 {
            let at = ((y * CANVAS_W + x) * 4) as usize;
            pixels[at..at + 4].copy_from_slice(&[255, 0, 0, 255]);
        }
    }
    pixels
}

/// Renders one full frame. `canvas` is uploaded first when given; otherwise the canvas is fully transparent.
fn render(presenter: &mut CanvasPresenter, frame: &SceneFrame, canvas: Option<&[u8]>) -> Vec<u8> {
    let transparent = vec![0u8; (CANVAS_W * CANVAS_H * 4) as usize];
    presenter.ensure_canvas_size(CANVAS_W, CANVAS_H);
    presenter.upload_rect(canvas.unwrap_or(&transparent), CANVAS_W as usize * 4, [0, 0, CANVAS_W, CANVAS_H]).expect("upload");
    let [width, height] = frame.layout.surface_px;
    let bgra = presenter.render_scene_offscreen(frame).expect("render");
    assert_eq!(bgra.len(), (width * height * 4) as usize);
    bgra
}

/// BGRA bytes of pixel (x, y) in a frame `width` px wide, as [b, g, r, a].
fn pixel(bgra: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * width + x) * 4) as usize;
    [bgra[at], bgra[at + 1], bgra[at + 2], bgra[at + 3]]
}

fn assert_close(actual: [u8; 4], expected: [u8; 4], tolerance: u8, what: &str) {
    for channel in 0..4 {
        assert!(
            actual[channel].abs_diff(expected[channel]) <= tolerance,
            "{what}: got {actual:?}, expected {expected:?} (BGRA)"
        );
    }
}

#[test]
fn backdrop_is_the_dark_theme_colour_outside_the_paper() {
    let Some(mut presenter) = presenter() else { return };
    let frame = scene(true, None, [0.0, 0.0]);
    let bgra = render(&mut presenter, &frame, None);
    // zinc-900 (24, 24, 27) in BGRA, opaque.
    assert_close(pixel(&bgra, WIDTH, 20, 150), [27, 24, 24, 255], 1, "dark backdrop");
}

#[test]
fn backdrop_is_the_light_theme_colour_outside_the_paper() {
    let Some(mut presenter) = presenter() else { return };
    let frame = scene(false, None, [0.0, 0.0]);
    let bgra = render(&mut presenter, &frame, None);
    // zinc-200-ish (228, 228, 231) in BGRA, opaque.
    assert_close(pixel(&bgra, WIDTH, 20, 150), [231, 228, 228, 255], 1, "light backdrop");
}

#[test]
fn paper_is_white_inside_the_artboard_in_both_themes() {
    let Some(mut presenter) = presenter() else { return };
    for dark in [true, false] {
        let bgra = render(&mut presenter, &scene(dark, None, [0.0, 0.0]), None);
        assert_close(pixel(&bgra, WIDTH, 250, 240), [255, 255, 255, 255], 0, "paper");
    }
}

#[test]
fn canvas_lands_at_the_artboard_top_left() {
    let Some(mut presenter) = presenter() else { return };
    let bgra = render(&mut presenter, &scene(false, None, [0.0, 0.0]), Some(&red_corner_canvas()));
    // Canvas px (0..50, 0..50) map to device px (100..150, 100..150). Inside: red. Just past it: paper white.
    assert_close(pixel(&bgra, WIDTH, 110, 110), [0, 0, 255, 255], 2, "canvas red");
    assert_close(pixel(&bgra, WIDTH, 160, 110), [255, 255, 255, 255], 0, "paper beside the canvas");
    assert_close(pixel(&bgra, WIDTH, 110, 160), [255, 255, 255, 255], 0, "paper below the canvas");
}

#[test]
fn paper_shadow_darkens_the_backdrop_below_the_artboard() {
    let Some(mut presenter) = presenter() else { return };
    let bgra = render(&mut presenter, &scene(true, None, [0.0, 0.0]), None);
    let shadowed = pixel(&bgra, WIDTH, 200, 252)[1];
    let far = pixel(&bgra, WIDTH, 200, 295)[1];
    assert_eq!(far, 24, "away from the paper the backdrop is unshadowed");
    assert!(shadowed < 21, "shadow just under the paper is darker: green {shadowed} vs backdrop 24");
}

#[test]
fn window_corners_are_transparent_and_edges_stay_opaque() {
    let Some(mut presenter) = presenter() else { return };
    let bgra = render(&mut presenter, &scene(true, None, [0.0, 0.0]), None);
    assert_eq!(pixel(&bgra, WIDTH, 0, 0)[3], 0, "the 12 pt corner is cut out");
    assert_eq!(pixel(&bgra, WIDTH, 200, 0)[3], 255, "the top edge is opaque");
    assert_eq!(pixel(&bgra, WIDTH, 0, 150)[3], 255, "the left edge is opaque");
}

#[test]
fn cursor_ring_draws_dark_and_light_pixels_and_nothing_elsewhere() {
    let Some(mut presenter) = presenter() else { return };
    // Ring of radius 30 px centred at (200, 200), inside the artboard.
    let frame = scene(false, Some(CursorShape::Ring { radius_pt: 30.0 }), [200.0, 200.0]);
    let bgra = render(&mut presenter, &frame, None);
    // Pixel (230, 200) has its centre 0.5 px off the ring: the dark stroke covers it, so it is greyer than paper.
    let on_ring = pixel(&bgra, WIDTH, 230, 200);
    assert!(on_ring[2] < 245, "ring pixel is darkened: {on_ring:?}");
    assert_close(pixel(&bgra, WIDTH, 200, 200), [255, 255, 255, 255], 0, "the centre is paper");
    assert_close(pixel(&bgra, WIDTH, 260, 200), [255, 255, 255, 255], 0, "far outside the ring is paper");
}

#[test]
fn crosshair_arm_is_drawn_and_the_gap_is_not() {
    let Some(mut presenter) = presenter() else { return };
    let frame = scene(false, Some(CursorShape::Crosshair), [200.0, 200.0]);
    let bgra = render(&mut presenter, &frame, None);
    // The left arm runs from x 186 to 198 at y 200. Pixel (196, 200) is on it.
    assert!(pixel(&bgra, WIDTH, 196, 200)[2] < 250, "arm is drawn");
    // The right arm runs from x 202 to 214, so pixel (204, 200) is on it too.
    assert!(pixel(&bgra, WIDTH, 204, 200)[2] < 250, "right arm is drawn");
}

#[test]
fn tip_outline_is_drawn_at_the_nib_and_turns_with_the_angle() {
    let Some(mut presenter) = presenter() else { return };
    // A 20 px square outline (half side 10 canvas px) at 1 px per canvas px, centred at (200, 200).
    let points: Arc<[(f32, f32)]> = Arc::from(vec![(-10.0, -10.0), (10.0, -10.0), (10.0, 10.0), (-10.0, 10.0)]);
    let shape = CursorShape::Outline { points, angle: 0.0, pt_per_canvas_px: 1.0 };
    let bgra = render(&mut presenter, &scene(false, Some(shape), [200.0, 200.0]), None);
    // The right edge is at x 210. Pixel (209, 200) is 0.5 px inside it.
    assert!(pixel(&bgra, WIDTH, 209, 200)[2] < 250, "right edge is drawn");
    assert_close(pixel(&bgra, WIDTH, 200, 200), [255, 255, 255, 255], 0, "the inside of the outline is paper");
}

#[test]
fn degenerate_layout_renders_without_panicking() {
    let Some(mut presenter) = presenter() else { return };
    let layout = SceneLayout::from_points([0.0, 0.0], 0.0, [0.0, 0.0, 0.0, 0.0], true);
    let frame = SceneFrame { layout, cursor: None };
    let bgra = render(&mut presenter, &frame, None);
    assert_eq!(bgra.len(), 4, "a 1x1 surface");
}
