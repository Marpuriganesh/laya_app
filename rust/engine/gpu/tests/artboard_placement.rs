//! Offscreen check that canvas pixels land where input maps window points. A device pixel at window point p must show the
//! canvas texel that `canvasPointFromWindowPoint` (native_overlay.m) maps p to, within 1 px. The artboard may sit left of,
//! above or around the window, be larger than the window, or lie fully outside it. Like the other GPU tests, this returns
//! early when the machine has no GPU adapter.

use sketch_gpu::{CanvasPresenter, SceneFrame, SceneLayout};

const VIEW_W: u32 = 96;
const VIEW_H: u32 = 80;
const CANVAS_W: u32 = 8;
const CANVAS_H: u32 = 8;
/// Window corners are cut by the window radius, so pixels this close to a view corner are not compared.
const CORNER_PX: u32 = 12;
/// Zooms in device px per canvas texel. The brief covers 4x to 16x.
const ZOOMS: [f32; 3] = [4.0, 8.0, 16.0];

fn presenter() -> Option<CanvasPresenter> {
    match CanvasPresenter::new_offscreen() {
        Ok(presenter) => Some(presenter),
        Err(error) => {
            eprintln!("skipping GPU artboard placement test: {error}");
            None
        }
    }
}

/// RGBA ramp: red rises across x and green down y, so each canvas texel has its own colour. Alpha is opaque.
fn ramp_canvas() -> Vec<u8> {
    let mut pixels = Vec::with_capacity((CANVAS_W * CANVAS_H * 4) as usize);
    for y in 0..CANVAS_H {
        for x in 0..CANVAS_W {
            let red = 255.0 * (x as f32 + 0.5) / CANVAS_W as f32;
            let green = 255.0 * (y as f32 + 0.5) / CANVAS_H as f32;
            pixels.extend_from_slice(&[red.round() as u8, green.round() as u8, 0, 255]);
        }
    }
    pixels
}

fn render(presenter: &mut CanvasPresenter, frame: &SceneFrame, canvas: &[u8]) -> Vec<u8> {
    presenter.ensure_canvas_size(CANVAS_W, CANVAS_H);
    presenter.upload_rect(canvas, CANVAS_W as usize * 4, [0, 0, CANVAS_W, CANVAS_H]).expect("upload");
    presenter.render_scene_offscreen(frame).expect("render")
}

/// The window->canvas mapping the input uses (`canvasPointFromWindowPoint`). Window points are y up, as is the artboard
/// rect [x, y, w, h]; canvas texels are y down from the artboard's top edge.
fn canvas_point_from_window_point(window: [f32; 2], artboard: [f32; 4]) -> [f32; 2] {
    let [ax, ay, aw, ah] = artboard;
    let local_x = window[0] - ax;
    let inverted_y = ah - (window[1] - ay);
    [local_x * CANVAS_W as f32 / aw, inverted_y * CANVAS_H as f32 / ah]
}

/// Artboard [x, y, w, h] in window points (y up) for a top-left corner at (left, top) device px (y down), at `zoom` px
/// per canvas texel. At 1x backing scale, device px and points are the same.
fn artboard_pt(left: f32, top: f32, zoom: f32) -> [f32; 4] {
    let (w, h) = (CANVAS_W as f32 * zoom, CANVAS_H as f32 * zoom);
    [left, VIEW_H as f32 - top - h, w, h]
}

/// Renders the scene with and without the canvas, then checks every compared device pixel against the input mapping.
/// Inside the canvas the colour must match the texel within 1 px; outside it the canvas must not show at all.
fn assert_canvas_on_screen(presenter: &mut CanvasPresenter, artboard: [f32; 4], expect_visible: bool, label: &str) {
    let layout = SceneLayout::from_points([VIEW_W as f32, VIEW_H as f32], 1.0, artboard, false);
    let frame = SceneFrame { layout, cursor: None };
    let drawn = render(presenter, &frame, &ramp_canvas());
    let blank = render(presenter, &frame, &vec![0u8; (CANVAS_W * CANVAS_H * 4) as usize]);
    // One device px is 255 / width colour units in the ramp per texel; 1 px = 255 / artboard px. Half a unit of rounding.
    let tolerance = [255.0 / artboard[2] + 1.5, 255.0 / artboard[3] + 1.5];
    let mut checked = 0;
    for j in 0..VIEW_H {
        for i in 0..VIEW_W {
            let near_horizontal_edge = i < CORNER_PX || i + CORNER_PX >= VIEW_W;
            let near_vertical_edge = j < CORNER_PX || j + CORNER_PX >= VIEW_H;
            if near_horizontal_edge && near_vertical_edge {
                continue;
            }
            let window = [i as f32 + 0.5, VIEW_H as f32 - (j as f32 + 0.5)];
            let canvas = canvas_point_from_window_point(window, artboard);
            let at = ((j * VIEW_W + i) * 4) as usize;
            // Texels 1 px or more inside the edge: the bilinear ramp is linear there, and the artboard edge is far away.
            let inside = canvas[0] >= 1.0 && canvas[0] <= CANVAS_W as f32 - 1.0 && canvas[1] >= 1.0 && canvas[1] <= CANVAS_H as f32 - 1.0;
            let outside = canvas[0] < -1.0 || canvas[0] > CANVAS_W as f32 + 1.0 || canvas[1] < -1.0 || canvas[1] > CANVAS_H as f32 + 1.0;
            if inside {
                checked += 1;
                let expected = [255.0 * canvas[0] / CANVAS_W as f32, 255.0 * canvas[1] / CANVAS_H as f32];
                let (red, green) = (f32::from(drawn[at + 2]), f32::from(drawn[at + 1]));
                assert!(
                    (red - expected[0]).abs() <= tolerance[0] && (green - expected[1]).abs() <= tolerance[1],
                    "{label}: device px ({i},{j}) shows r{red} g{green}, but input maps it to canvas ({:.2},{:.2}), r{:.1} g{:.1}",
                    canvas[0],
                    canvas[1],
                    expected[0],
                    expected[1]
                );
            } else if outside {
                assert_eq!(&drawn[at..at + 4], &blank[at..at + 4], "{label}: device px ({i},{j}) is off the canvas but shows it");
            }
        }
    }
    if expect_visible {
        assert!(checked > 0, "{label}: no device px lies on the canvas, so the check proved nothing");
    } else {
        assert_eq!(checked, 0, "{label}: expected the artboard fully outside the view");
    }
}

#[test]
fn canvas_inside_the_window_lands_where_input_maps_it() {
    // 4x and 8x fit the 96 x 80 px window; at 16x the artboard is 128 px, so that case is in the tests below.
    let Some(mut presenter) = presenter() else { return };
    for zoom in [4.0, 8.0] {
        assert_canvas_on_screen(&mut presenter, artboard_pt(8.0, 8.0, zoom), true, &format!("inside {zoom}x"));
    }
}

#[test]
fn artboard_offset_negative_in_x_lands_where_input_maps_it() {
    let Some(mut presenter) = presenter() else { return };
    for zoom in ZOOMS {
        let width = CANVAS_W as f32 * zoom;
        assert_canvas_on_screen(&mut presenter, artboard_pt(-0.75 * width, 8.0, zoom), true, &format!("negative x {zoom}x"));
    }
}

#[test]
fn artboard_offset_negative_in_top_lands_where_input_maps_it() {
    let Some(mut presenter) = presenter() else { return };
    for zoom in ZOOMS {
        let height = CANVAS_H as f32 * zoom;
        assert_canvas_on_screen(&mut presenter, artboard_pt(8.0, -0.5 * height, zoom), true, &format!("negative top {zoom}x"));
    }
}

#[test]
fn artboard_offset_negative_in_both_lands_where_input_maps_it() {
    let Some(mut presenter) = presenter() else { return };
    for zoom in ZOOMS {
        let (width, height) = (CANVAS_W as f32 * zoom, CANVAS_H as f32 * zoom);
        assert_canvas_on_screen(&mut presenter, artboard_pt(-0.6 * width, -0.4 * height, zoom), true, &format!("negative both {zoom}x"));
    }
}

#[test]
fn artboard_larger_than_the_surface_lands_where_input_maps_it() {
    let Some(mut presenter) = presenter() else { return };
    // At 16x the 128 px artboard is wider and taller than the 96 x 80 px window, and starts above and left of it.
    assert_canvas_on_screen(&mut presenter, artboard_pt(-40.0, -30.0, 16.0), true, "larger than surface 16x");
}

#[test]
fn artboard_fully_outside_the_window_draws_no_canvas() {
    let Some(mut presenter) = presenter() else { return };
    for zoom in ZOOMS {
        let (width, height) = (CANVAS_W as f32 * zoom, CANVAS_H as f32 * zoom);
        assert_canvas_on_screen(&mut presenter, artboard_pt(-(width + 10.0), -(height + 10.0), zoom), false, &format!("outside up-left {zoom}x"));
        assert_canvas_on_screen(&mut presenter, artboard_pt(VIEW_W as f32 + 10.0, 10.0, zoom), false, &format!("outside right {zoom}x"));
    }
}
