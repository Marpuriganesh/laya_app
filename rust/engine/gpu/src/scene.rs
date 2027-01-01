//! One-surface scene (GPU path): the theme backdrop, the paper's drop shadow and paper, and the brush cursor are drawn on
//! the same surface as the canvas, in one frame. Everything here is in device px, y down, origin at the drawable's
//! top-left. AppKit gives points with y up, so `SceneLayout::from_points` does the conversion once.

use crate::present::ViewUniform;
use crate::surface::surface_pixels;
use bytemuck::{Pod, Zeroable};

/// Window corner radius in points. Matches the content view's 12 pt layer mask.
pub const WINDOW_RADIUS_PT: f32 = 12.0;
/// Paper corner radius in points. Matches the CoreGraphics paper path.
pub const PAPER_RADIUS_PT: f32 = 2.0;
/// Paper shadow offset, points downward (CoreGraphics offset (0, -4) in y-up space).
pub const SHADOW_OFFSET_PT: f32 = 4.0;
/// Shadow blur sigma in points. CoreGraphics' blur radius of 14 pt is about two sigma.
pub const SHADOW_SIGMA_PT: f32 = 7.0;
/// Paper border width in points. The stroke is centred on the paper edge.
pub const BORDER_WIDTH_PT: f32 = 1.0;

/// Where each part of the scene sits on the drawable, in device px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneLayout {
    /// Drawable size in px.
    pub surface_px: [u32; 2],
    /// Device px per point (the backing scale). Never zero or negative.
    pub px_per_pt: f32,
    /// Height of the drawable in points, used to flip y.
    pub view_height_pt: f32,
    /// Artboard as [x, y, width, height] in px, with (x, y) the top-left corner (y down).
    pub artboard_px: [f32; 4],
    pub dark: bool,
}

/// A non-finite or non-positive scale counts as 1x, the same rule as `surface_pixels`.
pub fn positive_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 { scale } else { 1.0 }
}

/// Clamps a length to be finite and at least zero, so a bad size makes an empty area, never a panic or a flipped one.
pub fn non_negative(value: f32) -> f32 {
    if value.is_finite() { value.max(0.0) } else { 0.0 }
}

/// Keeps a position as it is, negative included: the artboard can sit left of or above the window when zoomed in.
/// Only a non-finite value becomes 0.
pub fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

impl SceneLayout {
    /// Builds the layout from AppKit units. `view_pt` is the drawable size in points. `artboard_pt` is [x, y, w, h] in
    /// window points with y up, so the artboard's top edge sits at `y + h`.
    pub fn from_points(view_pt: [f32; 2], px_per_pt: f32, artboard_pt: [f32; 4], dark: bool) -> Self {
        let scale = positive_scale(px_per_pt);
        let view = view_pt.map(non_negative);
        // Origin and top edge are positions, so they may be negative. Only the size is clamped.
        let [x, y, w, h] = [finite_or_zero(artboard_pt[0]), finite_or_zero(artboard_pt[1]), non_negative(artboard_pt[2]), non_negative(artboard_pt[3])];
        let top_from_view_top = finite_or_zero(view[1] - (y + h));
        Self {
            surface_px: [surface_pixels(view[0], scale), surface_pixels(view[1], scale)],
            px_per_pt: scale,
            view_height_pt: view[1],
            artboard_px: [x * scale, top_from_view_top * scale, w * scale, h * scale],
            dark,
        }
    }

    /// Converts a window point (y up) to a device px position (y down) on this drawable.
    pub fn point_px(&self, point_pt: [f32; 2]) -> [f32; 2] {
        [point_pt[0] * self.px_per_pt, (self.view_height_pt - point_pt[1]) * self.px_per_pt]
    }

    /// The canvas placement for the presenter: the artboard rect, with the paper's corner radius in px.
    pub fn canvas_view(&self) -> ViewUniform {
        let [x, y, w, h] = self.artboard_px;
        ViewUniform::new([x, y], [w, h], PAPER_RADIUS_PT * self.px_per_pt)
    }

    /// The uniform the scene shaders read, built from this layout.
    pub fn uniform(&self) -> SceneUniform {
        let [x, y, w, h] = self.artboard_px;
        let s = self.px_per_pt;
        let (backdrop, shadow_alpha, border) = theme_colours(self.dark);
        SceneUniform {
            artboard: [x, y, x + w, y + h],
            surface_radii: [self.surface_px[0] as f32, self.surface_px[1] as f32, WINDOW_RADIUS_PT * s, PAPER_RADIUS_PT * s],
            shadow: [SHADOW_OFFSET_PT * s, SHADOW_SIGMA_PT * s, shadow_alpha, BORDER_WIDTH_PT * s],
            backdrop,
            border,
            dark_stroke: DARK_STROKE_RGBA,
            light_stroke: LIGHT_STROKE_RGBA,
        }
    }
}

/// Cursor strokes are drawn with these colours, the same as the CoreGraphics cursor: dark first, then white on top.
pub const DARK_STROKE_RGBA: [f32; 4] = [0.2, 0.2, 0.2, 0.4];
pub const LIGHT_STROKE_RGBA: [f32; 4] = [1.0, 1.0, 1.0, 0.9];

/// Backdrop colour, shadow alpha and paper border for a theme. Values are the CoreGraphics colours (8-bit sRGB values
/// divided by 255 for the backdrop), so the surface shows the same numbers with no colour conversion.
pub fn theme_colours(dark: bool) -> ([f32; 4], f32, [f32; 4]) {
    if dark {
        ([24.0 / 255.0, 24.0 / 255.0, 27.0 / 255.0, 1.0], 0.40, [0.3, 0.3, 0.3, 0.4])
    } else {
        ([228.0 / 255.0, 228.0 / 255.0, 231.0 / 255.0, 1.0], 0.18, [0.75, 0.75, 0.75, 0.8])
    }
}

/// Uniform for the scene shaders. Every field is a vec4 so the layout has no padding to match in WGSL.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SceneUniform {
    /// Artboard min (x, y) and max (z, w), px.
    pub artboard: [f32; 4],
    /// Surface size (x, y), window corner radius (z) and paper corner radius (w), px.
    pub surface_radii: [f32; 4],
    /// Shadow offset (x, px down), shadow sigma (y, px), shadow alpha (z), border width (w, px).
    pub shadow: [f32; 4],
    pub backdrop: [f32; 4],
    /// Paper border colour (rgb) and alpha (a).
    pub border: [f32; 4],
    pub dark_stroke: [f32; 4],
    pub light_stroke: [f32; 4],
}

/// Everything one frame draws: where the scene sits and the cursor, if it is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneFrame {
    pub layout: SceneLayout,
    pub cursor: Option<crate::cursor::CursorFrame>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artboard_top_left_is_flipped_into_device_rows() {
        // View 500x400 pt at 2x. Artboard at (10, 100) y-up, 200x150 pt: its top edge is 400 - 250 = 150 pt down.
        let layout = SceneLayout::from_points([500.0, 400.0], 2.0, [10.0, 100.0, 200.0, 150.0], false);
        assert_eq!(layout.surface_px, [1000, 800]);
        assert_eq!(layout.artboard_px, [20.0, 300.0, 400.0, 300.0]);
    }

    #[test]
    fn zero_and_negative_inputs_make_an_empty_scene_not_a_panic() {
        let layout = SceneLayout::from_points([0.0, -5.0], 0.0, [0.0, 0.0, -10.0, f32::NAN], true);
        assert_eq!(layout.surface_px, [1, 1]);
        assert_eq!(layout.px_per_pt, 1.0);
        assert_eq!(layout.artboard_px[2], 0.0);
        assert_eq!(layout.artboard_px[3], 0.0);
    }

    #[test]
    fn point_px_flips_y_and_scales() {
        let layout = SceneLayout::from_points([100.0, 50.0], 2.0, [0.0, 0.0, 10.0, 10.0], false);
        assert_eq!(layout.point_px([3.0, 0.0]), [6.0, 100.0]);
        assert_eq!(layout.point_px([0.0, 50.0]), [0.0, 0.0]);
    }

    #[test]
    fn out_of_range_points_are_not_clamped_to_the_view() {
        // A cursor off the drawable is still a valid position; the shader clips it.
        let layout = SceneLayout::from_points([100.0, 100.0], 1.0, [0.0, 0.0, 10.0, 10.0], false);
        assert_eq!(layout.point_px([-20.0, 120.0]), [-20.0, -20.0]);
    }

    #[test]
    fn canvas_view_uses_the_paper_radius_in_px() {
        let layout = SceneLayout::from_points([300.0, 300.0], 2.0, [10.0, 10.0, 100.0, 50.0], false);
        let view = layout.canvas_view();
        assert_eq!(view.corner_radius_px, 4.0);
        assert_eq!(view.size_px, [200.0, 100.0]);
    }

    #[test]
    fn backdrop_matches_the_coregraphics_theme_values() {
        let dark = SceneLayout::from_points([10.0, 10.0], 1.0, [0.0; 4], true).uniform();
        let light = SceneLayout::from_points([10.0, 10.0], 1.0, [0.0; 4], false).uniform();
        assert_eq!(dark.backdrop, [24.0 / 255.0, 24.0 / 255.0, 27.0 / 255.0, 1.0]);
        assert_eq!(light.backdrop, [228.0 / 255.0, 228.0 / 255.0, 231.0 / 255.0, 1.0]);
        assert_eq!(dark.shadow[2], 0.40);
        assert_eq!(light.shadow[2], 0.18);
    }

    #[test]
    fn uniform_carries_device_px_radii_and_shadow() {
        let uniform = SceneLayout::from_points([10.0, 10.0], 2.0, [0.0; 4], false).uniform();
        assert_eq!(uniform.surface_radii[2], 24.0, "window radius is 12 pt at 2x");
        assert_eq!(uniform.surface_radii[3], 4.0, "paper radius is 2 pt at 2x");
        assert_eq!(uniform.shadow[0], 8.0, "shadow drop is 4 pt at 2x");
        assert_eq!(uniform.shadow[3], 2.0, "border is 1 pt at 2x");
    }

    #[test]
    fn scene_uniform_is_seven_vec4s() {
        assert_eq!(std::mem::size_of::<SceneUniform>(), 112);
    }

    #[test]
    fn artboard_origin_left_of_or_above_the_window_is_kept() {
        // View 100x100 pt at 1x. Origin x -30 pt; the artboard top (y 90 + h 40 = 130) is 30 pt above the view top.
        let layout = SceneLayout::from_points([100.0, 100.0], 1.0, [-30.0, 90.0, 50.0, 40.0], false);
        assert_eq!(layout.artboard_px, [-30.0, -30.0, 50.0, 40.0]);
        // Only non-finite positions are zeroed.
        let layout = SceneLayout::from_points([100.0, 100.0], 1.0, [f32::NAN, f32::NEG_INFINITY, 10.0, 10.0], false);
        // y = -inf becomes 0, so the top edge is 100 - (0 + 10) = 90.
        assert_eq!(layout.artboard_px, [0.0, 90.0, 10.0, 10.0]);
    }

    #[test]
    fn positive_scale_and_non_negative_reject_bad_values() {
        assert_eq!(positive_scale(0.0), 1.0);
        assert_eq!(positive_scale(-2.0), 1.0);
        assert_eq!(positive_scale(f32::NAN), 1.0);
        assert_eq!(positive_scale(2.0), 2.0);
        assert_eq!(non_negative(-1.0), 0.0);
        assert_eq!(non_negative(f32::INFINITY), 0.0);
        assert_eq!(non_negative(3.0), 3.0);
    }
}
