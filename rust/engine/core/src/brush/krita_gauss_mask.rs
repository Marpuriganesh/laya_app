// SPDX-FileCopyrightText: 2004, 2007-2009 Cyrille Berger <cberger@cberger.net>
// SPDX-FileCopyrightText: 2010 Lukáš Tvrdý <lukast.dev@gmail.com>
// SPDX-FileCopyrightText: 2011 Geoffry Song <goffrie@gmail.com>
//
// SPDX-License-Identifier: GPL-2.0-or-later

//! Port of Krita's `KisGaussCircleMaskGenerator` (preset `MaskGenerator id="gauss"`).
//!
//! The edge is an error-function profile, not a linear ramp. Krita stores *transparency*
//! (0 = opaque, 255 = clear). Anti-aliasing uses Krita's `KisAntialiasingFadeMaker`: the last
//! pixel before the edge is ramped linearly to clear at the radius, and anything past the radius
//! is clear.

use super::krita_mask::{clamp_softness, finite_aspect, is_usable_extent, supersample_factor, supersampled_alpha};

/// Krita `M_SQRT_2`.
const SQRT_2: f64 = std::f64::consts::SQRT_2;
/// Krita clamps a fade of exactly 0 or 1 to these, so the erf profile stays finite.
const FADE_EPSILON: f64 = 1e-6;
/// Krita's 6761 / 10000 / 12500 constants, which define the erf profile width.
const PROFILE_SCALE: f64 = 6761.0;
const PROFILE_OFFSET: f64 = 10000.0;
const DISTANCE_SCALE: f64 = 12500.0;

/// Error function. Krita uses the C library `erf`; this is the power series
/// `erf(x) = 2/√π · e^(-x²) · Σ 2ⁿ x^(2n+1) / (1·3·…·(2n+1))`.
/// Every term is positive for `x > 0`, so there is no cancellation. `|x| >= 6` returns ±1 (erf(6) = 1 - 2e-17).
fn erf(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    let magnitude = x.abs();
    if magnitude >= 6.0 {
        return x.signum();
    }
    let squared = magnitude * magnitude;
    let mut term = magnitude;
    let mut sum = magnitude;
    for n in 1..200 {
        term *= 2.0 * squared / (2 * n + 1) as f64;
        sum += term;
        if term <= sum * 1e-17 {
            break;
        }
    }
    let series = 2.0 / std::f64::consts::PI.sqrt() * (-squared).exp() * sum;
    series.copysign(x)
}

/// Krita's fade: a fade of 0 becomes `1e-6`, a fade of 1 becomes `1 - 1e-6`.
fn gauss_fade(softness: f32) -> f64 {
    let fade = clamp_softness(softness) as f64;
    if fade <= 0.0 {
        FADE_EPSILON
    } else if fade >= 1.0 {
        1.0 - FADE_EPSILON
    } else {
        fade
    }
}

/// The erf table covers `[-ERF_TABLE_LIMIT, ERF_TABLE_LIMIT]` in `ERF_TABLE_INTERVALS` equal steps (both ends included).
/// Outside that range `erf` is ±1 to f32 precision. The GPU shader (`shaders/dab.wgsl`) repeats these two values.
pub const ERF_TABLE_LIMIT: f64 = 6.0;
pub const ERF_TABLE_INTERVALS: usize = 4096;

/// `erf` sampled on the table grid, as f32 for upload to the GPU. Linear interpolation between neighbours
/// has an error near 1e-6 at this spacing, far below one 8-bit step.
pub fn erf_table() -> Vec<f32> {
    (0..=ERF_TABLE_INTERVALS)
        .map(|index| {
            let x = -ERF_TABLE_LIMIT + 2.0 * ERF_TABLE_LIMIT * index as f64 / ERF_TABLE_INTERVALS as f64;
            erf(x) as f32
        })
        .collect()
}

/// The per-dab constants of `KritaGaussMask`, as plain values, for a GPU shader that evaluates the same falloff.
/// See `KritaGaussMask::transparency_at` and `GaussProfile::transparency` for the formulas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GaussMaskCoefficients {
    pub empty: bool,
    pub antialias: bool,
    /// Supersampling grid per axis (1, 3 or 6).
    pub supersample: usize,
    pub radius: f32,
    pub y_coef: f32,
    pub fade_start: f32,
    /// Transparency at `fade_start` (an integer 0..=255, stored as f32).
    pub fade_start_value: f32,
    pub fade_coeff: f32,
    pub center: f32,
    pub alpha_factor: f32,
    pub distance_factor: f32,
    pub cos_a: f32,
    pub sin_a: f32,
}

/// Erf profile parameters for one dab, as in `KisGaussCircleMaskGenerator::Private`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GaussProfile {
    /// Krita `center`: half-width of the erf transition, in profile units.
    center: f64,
    /// Krita `alphafactor = 255 / (2 erf(center))`: scales the profile to full alpha at the centre.
    alpha_factor: f64,
    /// Krita `distfactor`: maps a distance in pixels to profile units.
    distance_factor: f64,
}

impl GaussProfile {
    /// Krita `KisGaussCircleMaskGenerator` constructor and `setScale`, for a dab `width` px wide.
    /// `fade = 1 - hfade`, so softness 1 gives the widest transition.
    fn new(width: f64, fade: f64) -> Self {
        let center = 2.5 * (PROFILE_SCALE * fade - PROFILE_OFFSET) / (SQRT_2 * PROFILE_SCALE * fade);
        Self {
            center,
            alpha_factor: 255.0 / (2.0 * erf(center)),
            distance_factor: SQRT_2 * DISTANCE_SCALE / (PROFILE_SCALE * fade * width / 2.0),
        }
    }

    /// Krita `Private::value`: transparency at `dist` pixels from the centre. The alpha is
    /// truncated to an integer, as Krita's `quint8` does, and clamped to [0, 255].
    fn transparency(&self, dist: f64) -> u8 {
        let scaled = dist * self.distance_factor;
        let alpha = self.alpha_factor * (erf(scaled + self.center) - erf(scaled - self.center));
        let alpha_u8 = alpha.clamp(0.0, 255.0) as u8;
        255 - alpha_u8
    }
}

/// Gauss falloff for one auto-brush dab.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KritaGaussMask {
    /// Krita `radius = effectiveSrcWidth / 2`: beyond it the dab is clear.
    radius: f64,
    /// Ellipse y-scale, Krita `ycoef = 1 / ratio`.
    y_coef: f64,
    antialias: bool,
    empty: bool,
    profile: GaussProfile,
    /// Krita `KisAntialiasingFadeMaker`: the distance where the 1 px edge ramp starts.
    fade_start: f64,
    /// Transparency at `fade_start`, and the per-pixel ramp slope to 255 at the radius.
    fade_start_value: u8,
    fade_coeff: f64,
    /// Krita scalar supersampling grid per axis, chosen once from the dab size.
    supersample: usize,
    cos_a: f32,
    sin_a: f32,
}

impl KritaGaussMask {
    /// Builds the falloff for a dab of `radius` pixels, with `softness` in [0, 1] (1 = fully soft).
    /// Krita's `hfade` is `1 - softness`, so this uses `fade = softness`.
    pub fn new(radius: f32, aspect_ratio: f32, angle_rad: f32, softness: f32, antialias: bool) -> Self {
        let width = 2.0 * radius;
        let ratio = finite_aspect(aspect_ratio);
        let empty = !is_usable_extent(width);
        let width64 = if empty { 1.0 } else { width as f64 };
        let profile = GaussProfile::new(width64, gauss_fade(softness));
        let radius_px = width64 / 2.0;
        // Krita `setRadius`: the fade starts one pixel inside the radius.
        let fade_start = (radius_px - 1.0).max(0.0);
        let fade_start_value = profile.transparency(fade_start);
        let fade_coeff = (255.0 - fade_start_value as f64).max(0.0) / (radius_px - fade_start);
        Self {
            radius: radius_px,
            y_coef: 1.0 / ratio as f64,
            antialias,
            empty,
            profile,
            fade_start,
            fade_start_value,
            fade_coeff,
            supersample: supersample_factor(width, width * ratio, antialias),
            cos_a: angle_rad.cos(),
            sin_a: angle_rad.sin(),
        }
    }

    /// The constants the GPU shader needs. Same values `transparency_at` uses, rounded to f32.
    pub fn coefficients(&self) -> GaussMaskCoefficients {
        GaussMaskCoefficients {
            empty: self.empty,
            antialias: self.antialias,
            supersample: self.supersample,
            radius: self.radius as f32,
            y_coef: self.y_coef as f32,
            fade_start: self.fade_start as f32,
            fade_start_value: self.fade_start_value as f32,
            fade_coeff: self.fade_coeff as f32,
            center: self.profile.center as f32,
            alpha_factor: self.profile.alpha_factor as f32,
            distance_factor: self.profile.distance_factor as f32,
            cos_a: self.cos_a,
            sin_a: self.sin_a,
        }
    }

    /// Alpha (255 = opaque) at canvas offset `(dx, dy)` from the dab centre.
    #[inline]
    pub fn alpha_at_pixel(&self, dx: f32, dy: f32) -> u8 {
        supersampled_alpha(dx, dy, self.supersample, self.cos_a, self.sin_a, |x, y| self.transparency_at(x, y))
    }

    /// Krita `valueAt` plus `KisAntialiasingFadeMaker::needFade`, at brush-local `(x, y)`.
    /// Returns transparency (0 = opaque, 255 = clear).
    #[inline]
    fn transparency_at(&self, x_local: f32, y_local: f32) -> u8 {
        if self.empty {
            return 255;
        }
        let dist = (x_local as f64).hypot(y_local as f64 * self.y_coef);
        if dist > self.radius {
            return 255;
        }
        if self.antialias && dist > self.fade_start {
            let ramp = self.fade_start_value as f64 + (dist - self.fade_start) * self.fade_coeff;
            return ramp.clamp(0.0, 255.0) as u8;
        }
        self.profile.transparency(dist)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gauss(radius: f32, softness: f32, antialias: bool) -> KritaGaussMask {
        KritaGaussMask::new(radius, 1.0, 0.0, softness, antialias)
    }

    #[test]
    fn erf_matches_reference_values() {
        // Reference values from the standard tables (erf(0.5), erf(1), erf(2)).
        assert!((erf(0.5) - 0.520_499_877_813_046_5).abs() < 1e-12);
        assert!((erf(1.0) - 0.842_700_792_949_714_9).abs() < 1e-12);
        assert!((erf(2.0) - 0.995_322_265_018_952_7).abs() < 1e-12);
        assert_eq!(erf(0.0), 0.0);
        assert!((erf(-1.0) + 0.842_700_792_949_714_9).abs() < 1e-12);
    }

    #[test]
    fn erf_table_matches_erf_on_its_grid() {
        let table = erf_table();
        assert_eq!(table.len(), ERF_TABLE_INTERVALS + 1);
        assert_eq!(table[0], -1.0);
        assert_eq!(table[ERF_TABLE_INTERVALS], 1.0);
        // Linear interpolation between neighbours must stay within 1e-5 of erf at off-grid points.
        let step = 2.0 * ERF_TABLE_LIMIT / ERF_TABLE_INTERVALS as f64;
        for probe in [-5.3_f64, -1.2, -0.01, 0.0, 0.77, 3.3, 5.9] {
            let position = (probe + ERF_TABLE_LIMIT) / step;
            let index = position.floor() as usize;
            let fraction = position - position.floor();
            let lerp = table[index] as f64 * (1.0 - fraction) + table[index + 1] as f64 * fraction;
            assert!((lerp - erf(probe)).abs() < 1e-5, "erf({probe}) interpolated {lerp}");
        }
    }

    #[test]
    fn coefficients_reproduce_the_transparency_formula() {
        // The GPU evaluates the profile from these constants: rebuild one sample by hand and compare.
        let mask = gauss(10.0, 0.5, false);
        let c = mask.coefficients();
        let dist = 7.0_f64;
        let scaled = dist * c.distance_factor as f64;
        let alpha = c.alpha_factor as f64 * (erf(scaled + c.center as f64) - erf(scaled - c.center as f64));
        assert_eq!(255 - alpha.clamp(0.0, 255.0) as u8, mask.profile.transparency(dist));
        assert_eq!(c.supersample, 1);
        assert_eq!(c.fade_start_value, mask.fade_start_value as f32);
    }

    #[test]
    fn erf_saturates_and_handles_extremes() {
        assert_eq!(erf(6.0), 1.0);
        assert_eq!(erf(-2.6e9), -1.0);
        assert_eq!(erf(f64::INFINITY), 1.0);
        assert!(erf(f64::NAN).is_nan());
    }

    #[test]
    fn profile_centre_is_opaque_at_softness_half() {
        // Hand check: width 20, fade 0.5 -> centre = -3.4615, alpha factor = -127.5, transparency at 0 = 0.
        let profile = GaussProfile::new(20.0, 0.5);
        assert!((profile.center + 3.461_539_2).abs() < 1e-5);
        assert_eq!(profile.transparency(0.0), 0);
    }

    #[test]
    fn soft_profile_matches_krita_hand_values() {
        // Width 20, softness 0.5, no AA. Values from Krita's formula: 255 - trunc(alpha).
        let mask = gauss(10.0, 0.5, false);
        assert_eq!(255 - mask.alpha_at_pixel(5.0, 0.0), 30);
        assert_eq!(255 - mask.alpha_at_pixel(9.5, 0.0), 251);
        assert_eq!(255 - mask.alpha_at_pixel(10.5, 0.0), 255);
    }

    #[test]
    fn antialias_ramps_the_last_pixel_to_clear() {
        // Width 20, softness 0.5, AA on: fade starts at 9 (transparency 246), slope 9 per px.
        let mask = gauss(10.0, 0.5, true);
        assert_eq!(mask.fade_start_value, 246);
        assert!((mask.fade_coeff - 9.0).abs() < 1e-9);
        // dist 9.5 -> 246 + 0.5 * 9 = 250.5, truncated to transparency 250, so alpha 5.
        assert_eq!(mask.alpha_at_pixel(9.5, 0.0), 5);
        // At the radius the ramp reaches 255 (clear), and beyond it stays clear.
        assert_eq!(mask.alpha_at_pixel(10.5, 0.0), 0);
    }

    #[test]
    fn zero_softness_is_a_hard_edge_at_the_radius() {
        let mask = gauss(10.0, 0.0, false);
        assert_eq!(mask.alpha_at_pixel(9.5, 0.0), 255);
        assert_eq!(mask.alpha_at_pixel(9.99, 0.0), 255);
        assert_eq!(mask.alpha_at_pixel(10.01, 0.0), 0);
    }

    #[test]
    fn full_softness_stays_finite() {
        let mask = gauss(10.0, 1.0, false);
        let mut previous = 255;
        for step in 0..=20 {
            let alpha = mask.alpha_at_pixel(step as f32 * 0.5, 0.0);
            assert!(alpha <= previous, "alpha rose at step {step}");
            previous = alpha;
        }
    }

    #[test]
    fn out_of_range_softness_is_clamped() {
        for softness in [-1.0_f32, 2.0, f32::NAN] {
            let mask = gauss(10.0, softness, true);
            assert_eq!(mask.alpha_at_pixel(0.0, 0.0), 255, "softness {softness}");
            assert_eq!(mask.alpha_at_pixel(100.0, 0.0), 0, "softness {softness}");
        }
    }

    #[test]
    fn empty_extents_paint_nothing_and_do_not_panic() {
        for radius in [0.0_f32, -3.0, f32::NAN, f32::INFINITY] {
            let mask = gauss(radius, 0.5, true);
            assert_eq!(mask.alpha_at_pixel(0.0, 0.0), 0, "radius {radius}");
        }
    }

    #[test]
    fn aspect_ratio_squashes_the_vertical_radius() {
        // Ratio 0.5: the vertical extent is half the horizontal one.
        let mask = KritaGaussMask::new(10.0, 0.5, 0.0, 0.0, false);
        assert_eq!(mask.alpha_at_pixel(0.0, 9.0), 0);
        assert_eq!(mask.alpha_at_pixel(9.0, 0.0), 255);
    }

    #[test]
    fn tiny_aa_dab_uses_six_by_six_average() {
        // Width 0.5 px, softness 0.5, AA on: 6x6 grid at offsets s/6 from the pixel centre.
        // Reference from the Krita formula in Python: centre pixel alpha = 13.
        let mask = gauss(0.25, 0.5, true);
        assert_eq!(mask.supersample, 6);
        assert_eq!(mask.alpha_at_pixel(0.0, 0.0), 13);
    }
}
