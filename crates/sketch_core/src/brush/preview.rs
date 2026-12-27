//! Paints the standard library preview: one S-curve stroke with a pressure taper, using a loaded brush.
//!
//! Each call makes its own engine and canvas, so the live engine that the user is drawing with is never
//! touched. The brush diameter is only ever reduced, so the stroke fits the preview height.

use crate::brush::preset_load::LoadedBrush;
use crate::brush::{BrushConfig, PixelBrushEngine};
use crate::composite::CompositeStack;
use crate::stroke::StrokeEvent;

/// Number of input samples after the first one. The stroke has one more event than this.
const PREVIEW_STEP_COUNT: usize = 48;
/// Time the stroke takes, in seconds. Only the speed matters to the engine.
const PREVIEW_DURATION_SECONDS: f32 = 0.8;
/// Empty space on the left and right, as a fraction of the width.
const HORIZONTAL_MARGIN_FRACTION: f32 = 0.08;
/// Height of the S wave from its centre line, as a fraction of the height.
const WAVE_AMPLITUDE_FRACTION: f32 = 0.22;
/// Largest brush diameter, as a fraction of the height. Bigger brushes are scaled down to this.
const MAX_DIAMETER_FRACTION: f32 = 0.55;
/// Smallest diameter used, so a zero or negative brush size still paints a visible dot.
const MIN_DIAMETER: f32 = 1.0;
/// Pressure at the two ends of the stroke. The middle reaches 1.0.
const TAPER_MIN_PRESSURE: f32 = 0.15;
/// Eraser backdrop: a solid band wide enough to show both edges left by the eraser's cut.
/// Its diameter is the largest of: `BAND_MIN_FRACTION` of the height, `BAND_OVER_ERASER` times the eraser,
/// then capped at `BAND_MAX_FRACTION` of the height.
const BAND_MIN_FRACTION: f32 = 0.4;
const BAND_OVER_ERASER: f32 = 2.0;
const BAND_MAX_FRACTION: f32 = 0.8;

/// RGBA8 pixels of the preview on a transparent background, `width * height * 4` bytes.
/// Empty when either side is zero. Pixels without ink have alpha 0. An unsupported engine gives a blank strip.
pub fn render_preview(loaded: &LoadedBrush, width: u32, height: u32) -> Vec<u8> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let mut stack = CompositeStack::with_background(width, height, [0, 0, 0, 0], false);
    if loaded.engine_supported {
        let fitted = fitted_config(&loaded.config, height);
        // An eraser on a transparent canvas would erase nothing, so it first gets a solid band to cut into.
        if fitted.is_erase {
            paint_s_curve(&mut PixelBrushEngine::new(eraser_backdrop_config(&fitted, height)), &mut stack, width, height);
        }
        paint_s_curve(&mut PixelBrushEngine::new(fitted), &mut stack, width, height);
    }
    stack.get_display_pixels().to_vec()
}

/// A plain solid ink band for the eraser preview to cut through. Same shape of path, no dynamics or texture,
/// so the cut edges are easy to see. Diameter follows the `BAND_*` constants.
pub fn eraser_backdrop_config(eraser: &BrushConfig, height: u32) -> BrushConfig {
    let h = height as f32;
    let diameter = (h * BAND_MIN_FRACTION).max(eraser.diameter * BAND_OVER_ERASER).min(h * BAND_MAX_FRACTION);
    BrushConfig {
        diameter: diameter.max(MIN_DIAMETER),
        is_erase: false,
        blend_mode: crate::brush::ColorBlendMode::Normal,
        color: BrushConfig::native_app_default().color,
        texture: None,
        texture_by_pressure: false,
        pressure_lut: None,
        dynamics: crate::brush::dynamics::BrushDynamicsConfig::default(),
        ..BrushConfig::native_app_default()
    }
}

/// The brush config with its diameter limited to `MAX_DIAMETER_FRACTION` of `height`, never below `MIN_DIAMETER`.
pub fn fitted_config(config: &BrushConfig, height: u32) -> BrushConfig {
    let max_diameter = height as f32 * MAX_DIAMETER_FRACTION;
    let mut fitted = config.clone();
    fitted.diameter = config.diameter.min(max_diameter).max(MIN_DIAMETER);
    fitted
}

/// Pressure at position `t` in [0, 1] along the stroke: `sin(pi t)^0.85` rises from the start,
/// peaks in the middle and falls at the end. The exponent below 1 keeps the swell full for longer.
/// The result is scaled into [TAPER_MIN_PRESSURE, 1].
pub fn taper_pressure(t: f32) -> f32 {
    // NaN counts as the start. sin(pi) is a tiny negative number in f32, so it is clamped to 0 before powf.
    let clamped = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
    let swell = (std::f32::consts::PI * clamped).sin().max(0.0).powf(0.85);
    TAPER_MIN_PRESSURE + (1.0 - TAPER_MIN_PRESSURE) * swell
}

/// Position of the S curve at `t` in [0, 1]: left to right across the width, with one full sine wave.
fn s_curve_point(t: f32, width: u32, height: u32) -> (f32, f32) {
    let (w, h) = (width as f32, height as f32);
    let x = w * (HORIZONTAL_MARGIN_FRACTION + (1.0 - 2.0 * HORIZONTAL_MARGIN_FRACTION) * t);
    let y = h * 0.5 - (2.0 * std::f32::consts::PI * t).sin() * h * WAVE_AMPLITUDE_FRACTION;
    (x, y)
}

fn paint_s_curve(engine: &mut PixelBrushEngine, stack: &mut CompositeStack, width: u32, height: u32) {
    for index in 0..=PREVIEW_STEP_COUNT {
        let t = index as f32 / PREVIEW_STEP_COUNT as f32;
        let (x, y) = s_curve_point(t, width, height);
        let time = t * PREVIEW_DURATION_SECONDS;
        let event = StrokeEvent::new(x, y, taper_pressure(t), time);
        if index == 0 {
            engine.begin_stroke_on_stack(event, stack);
        } else {
            engine.paint_to_stack(event, stack);
        }
    }
    engine.finish_stroke_on_stack(stack);
    engine.end_stroke();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded_with_diameter(diameter: f32, engine_supported: bool) -> LoadedBrush {
        let mut config = BrushConfig::native_app_default();
        config.diameter = diameter;
        LoadedBrush { paintop_id: "pixelbrush".into(), engine_supported, config, ignored: Vec::new(), dynamics_curves: Vec::new(), spacing_pair: Default::default(), painted: Vec::new() }
    }

    fn ink_pixel_count(pixels: &[u8]) -> usize {
        pixels.chunks_exact(4).filter(|px| px[3] != 0).count()
    }

    #[test]
    fn zero_sized_canvas_gives_no_pixels() {
        let loaded = loaded_with_diameter(12.0, true);
        assert!(render_preview(&loaded, 0, 40).is_empty());
        assert!(render_preview(&loaded, 40, 0).is_empty());
    }

    #[test]
    fn output_is_rgba_for_the_requested_size() {
        let loaded = loaded_with_diameter(12.0, true);
        assert_eq!(render_preview(&loaded, 96, 40).len(), 96 * 40 * 4);
        assert_eq!(render_preview(&loaded, 1, 1).len(), 4);
    }

    #[test]
    fn supported_brush_paints_visible_ink() {
        let loaded = loaded_with_diameter(12.0, true);
        assert!(ink_pixel_count(&render_preview(&loaded, 120, 48)) > 0);
    }

    #[test]
    fn unsupported_engine_gives_a_blank_transparent_strip() {
        let loaded = loaded_with_diameter(12.0, false);
        let pixels = render_preview(&loaded, 60, 30);
        assert_eq!(pixels.len(), 60 * 30 * 4);
        assert_eq!(ink_pixel_count(&pixels), 0);
    }

    #[test]
    fn background_is_transparent_and_ink_is_opaque_dark() {
        let loaded = loaded_with_diameter(12.0, true);
        let pixels = render_preview(&loaded, 120, 48);
        assert_eq!(pixels[3], 0, "top-left corner has no ink");
        let opaque_ink = pixels.chunks_exact(4).find(|px| px[3] == 255).expect("some ink is fully opaque");
        assert!(opaque_ink[0] < 128 && opaque_ink[1] < 128 && opaque_ink[2] < 128);
    }

    #[test]
    fn fitted_config_keeps_a_small_brush_and_limits_a_big_one() {
        let small = BrushConfig { diameter: 10.0, ..BrushConfig::native_app_default() };
        assert_eq!(fitted_config(&small, 40).diameter, 10.0);
        let big = BrushConfig { diameter: 500.0, ..BrushConfig::native_app_default() };
        assert!((fitted_config(&big, 40).diameter - 22.0).abs() < 1e-4);
    }

    #[test]
    fn fitted_config_never_goes_below_the_minimum_for_zero_or_negative_sizes() {
        for diameter in [0.0, -5.0] {
            let config = BrushConfig { diameter, ..BrushConfig::native_app_default() };
            assert_eq!(fitted_config(&config, 40).diameter, MIN_DIAMETER);
        }
    }

    #[test]
    fn taper_pressure_starts_and_ends_thin_and_peaks_in_the_middle() {
        assert!((taper_pressure(0.0) - TAPER_MIN_PRESSURE).abs() < 1e-5);
        assert!((taper_pressure(1.0) - TAPER_MIN_PRESSURE).abs() < 1e-5);
        assert!((taper_pressure(0.5) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn taper_pressure_clamps_out_of_range_positions() {
        assert!((taper_pressure(-3.0) - TAPER_MIN_PRESSURE).abs() < 1e-5);
        assert!((taper_pressure(7.0) - TAPER_MIN_PRESSURE).abs() < 1e-5);
        assert!((taper_pressure(f32::NAN) - TAPER_MIN_PRESSURE).abs() < 1e-5);
    }

    #[test]
    fn s_curve_runs_left_to_right_with_the_wave_in_the_middle_band() {
        let (start_x, _) = s_curve_point(0.0, 200, 50);
        let (end_x, _) = s_curve_point(1.0, 200, 50);
        assert!(start_x < end_x);
        let (_, quarter_y) = s_curve_point(0.25, 200, 50);
        assert!(quarter_y < 25.0, "the wave should rise above the centre line first");
    }

    #[test]
    fn eraser_preview_cuts_through_a_visible_band() {
        let mut eraser = loaded_with_diameter(6.0, true);
        eraser.config.is_erase = true;
        let erased = render_preview(&eraser, 120, 48);
        let band = BrushConfig { is_erase: false, ..eraser.config.clone() };
        let band_only = render_preview(&LoadedBrush { config: eraser_backdrop_config(&band, 48), ..eraser.clone() }, 120, 48);
        assert!(ink_pixel_count(&erased) > 0, "eraser preview must leave ink on both sides of the cut");
        assert!(ink_pixel_count(&erased) < ink_pixel_count(&band_only), "the cut must remove some of the band");
    }

    #[test]
    fn eraser_backdrop_is_solid_and_wider_than_the_eraser() {
        let eraser = BrushConfig { diameter: 10.0, is_erase: true, ..BrushConfig::native_app_default() };
        let band = eraser_backdrop_config(&eraser, 40);
        assert!(!band.is_erase);
        assert_eq!(band.blend_mode, crate::brush::ColorBlendMode::Normal);
        assert!(band.texture.is_none());
        assert!((band.diameter - 20.0).abs() < 1e-4, "2x the eraser, above the 0.4 height minimum");
        let huge = BrushConfig { diameter: 500.0, ..eraser.clone() };
        assert!((eraser_backdrop_config(&huge, 40).diameter - 32.0).abs() < 1e-4, "capped at 0.8 of height");
        let tiny = BrushConfig { diameter: 0.0, ..eraser.clone() };
        assert!((eraser_backdrop_config(&tiny, 40).diameter - 16.0).abs() < 1e-4, "minimum 0.4 of height");
    }

    #[test]
    fn tiny_canvas_paints_without_panicking() {
        let loaded = loaded_with_diameter(64.0, true);
        assert_eq!(render_preview(&loaded, 1, 1).len(), 4);
    }
}
