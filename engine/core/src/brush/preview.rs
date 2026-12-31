//! Paints the standard library preview: one S-curve stroke with a pressure taper, using a loaded brush.
//!
//! Each call makes its own engine and canvas, so the live engine that the user is drawing with is never
//! touched. The brush diameter is only ever reduced, so the stroke fits the preview height.

use crate::brush::preset_load::LoadedBrush;
use crate::brush::{BrushConfig, PixelBrushEngine};
use crate::composite::CompositeStack;
use crate::stroke::StrokeEvent;
use crate::brush::ColorBlendMode;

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
    let events: Vec<StrokeEvent> = (0..=PREVIEW_STEP_COUNT)
        .map(|index| {
            let t = index as f32 / PREVIEW_STEP_COUNT as f32;
            let (x, y) = s_curve_point(t, width, height);
            StrokeEvent::new(x, y, taper_pressure(t), t * PREVIEW_DURATION_SECONDS)
        })
        .collect();
    paint_events(engine, stack, &events);
}

/// Feeds `events` to the engine as one stroke: the first begins it, the rest extend it, then it is finished.
/// Expects at least one event.
fn paint_events(engine: &mut PixelBrushEngine, stack: &mut CompositeStack, events: &[StrokeEvent]) {
    for (index, event) in events.iter().enumerate() {
        if index == 0 {
            engine.begin_stroke_on_stack(*event, stack);
        } else {
            engine.paint_to_stack(*event, stack);
        }
    }
    engine.finish_stroke_on_stack(stack);
    engine.end_stroke();
}

/// One input sample of a Studio stroke. A sample with a non-finite x, y or time is dropped. Pressure and tilt
/// are clamped to their ranges; a non-finite pressure or tilt counts as 0.
pub fn sanitize_stroke_event(event: StrokeEvent) -> Option<StrokeEvent> {
    if !(event.x.is_finite() && event.y.is_finite() && event.time.is_finite()) {
        return None;
    }
    let finite_or_zero = |value: f32| if value.is_finite() { value } else { 0.0 };
    Some(StrokeEvent {
        pressure: finite_or_zero(event.pressure).clamp(0.0, 1.0),
        tilt_x: finite_or_zero(event.tilt_x).clamp(-1.0, 1.0),
        tilt_y: finite_or_zero(event.tilt_y).clamp(-1.0, 1.0),
        ..event
    })
}

/// The config a pad stroke is painted with: the preset as the Studio edits it, drawn as plain ink in `ink`.
/// An eraser paints ink here, as the drawing pad always has, so its stroke stays visible on the transparent pad.
pub fn pad_stroke_config(config: &BrushConfig, ink: [u8; 4]) -> BrushConfig {
    BrushConfig { color: ink, is_erase: false, blend_mode: ColorBlendMode::Normal, ..config.clone() }
}

/// RGBA8 pixels of one stroke on a `width` x `height` transparent pad, `width * height * 4` bytes, with the stroke at
/// its real size (no fitting). Empty when either side is zero. Invalid samples are dropped first. A stroke with no
/// usable sample, or an unsupported engine, gives a blank pad.
pub fn render_stroke(loaded: &LoadedBrush, width: u32, height: u32, events: &[StrokeEvent], ink: [u8; 4]) -> Vec<u8> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let mut stack = CompositeStack::with_background(width, height, [0, 0, 0, 0], false);
    let usable: Vec<StrokeEvent> = events.iter().copied().filter_map(sanitize_stroke_event).collect();
    if loaded.engine_supported && !usable.is_empty() {
        let config = pad_stroke_config(&loaded.config, ink);
        paint_events(&mut PixelBrushEngine::new(config), &mut stack, &usable);
    }
    stack.get_display_pixels().to_vec()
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

    #[test]
    fn stroke_with_no_samples_or_zero_size_is_blank_or_empty() {
        let loaded = loaded_with_diameter(12.0, true);
        assert!(render_stroke(&loaded, 0, 40, &[], [0, 0, 0, 255]).is_empty());
        let blank = render_stroke(&loaded, 40, 30, &[], [0, 0, 0, 255]);
        assert_eq!(blank.len(), 40 * 30 * 4);
        assert_eq!(ink_pixel_count(&blank), 0);
    }

    #[test]
    fn stroke_paints_ink_along_the_given_points() {
        let loaded = loaded_with_diameter(10.0, true);
        let events: Vec<StrokeEvent> = (0..10).map(|i| StrokeEvent::new(10.0 + i as f32 * 8.0, 30.0, 0.8, i as f32 * 0.02)).collect();
        let pixels = render_stroke(&loaded, 120, 60, &events, [20, 20, 20, 255]);
        assert_eq!(pixels.len(), 120 * 60 * 4);
        assert!(ink_pixel_count(&pixels) > 0);
    }

    #[test]
    fn stroke_drops_non_finite_samples_and_keeps_the_rest() {
        let loaded = loaded_with_diameter(10.0, true);
        let good = StrokeEvent::new(20.0, 20.0, 1.0, 0.0);
        let bad = [StrokeEvent::new(f32::NAN, 20.0, 1.0, 0.0), StrokeEvent::new(20.0, f32::INFINITY, 1.0, 0.0), StrokeEvent::new(20.0, 20.0, 1.0, f32::NAN)];
        let only_bad = render_stroke(&loaded, 40, 40, &bad, [0, 0, 0, 255]);
        assert_eq!(ink_pixel_count(&only_bad), 0);
        let mixed = [bad[0], good, bad[1]];
        assert!(ink_pixel_count(&render_stroke(&loaded, 40, 40, &mixed, [0, 0, 0, 255])) > 0);
    }

    #[test]
    fn sanitize_clamps_pressure_and_tilt_and_zeroes_nan_ones() {
        let clean = sanitize_stroke_event(StrokeEvent::with_tilt(1.0, 2.0, 9.0, 0.5, -4.0, 0.3)).unwrap();
        assert_eq!((clean.pressure, clean.tilt_x, clean.tilt_y), (1.0, -1.0, 0.3));
        let nan_pressure = sanitize_stroke_event(StrokeEvent::with_tilt(1.0, 2.0, f32::NAN, 0.5, f32::NAN, -9.0)).unwrap();
        assert_eq!((nan_pressure.pressure, nan_pressure.tilt_x, nan_pressure.tilt_y), (0.0, 0.0, -1.0));
        let negative = sanitize_stroke_event(StrokeEvent::new(1.0, 2.0, -0.5, 0.0)).unwrap();
        assert_eq!(negative.pressure, 0.0);
    }

    #[test]
    fn eraser_pad_stroke_paints_ink_in_the_given_color() {
        let mut eraser = loaded_with_diameter(10.0, true);
        eraser.config.is_erase = true;
        eraser.config.blend_mode = ColorBlendMode::Erase;
        let config = pad_stroke_config(&eraser.config, [9, 8, 7, 255]);
        assert!(!config.is_erase);
        assert_eq!(config.blend_mode, ColorBlendMode::Normal);
        assert_eq!(config.color, [9, 8, 7, 255]);
    }
}
