// SPDX-FileCopyrightText: 2004, 2007-2009 Cyrille Berger <cberger@cberger.net>
// SPDX-FileCopyrightText: 2010 Lukáš Tvrdý <lukast.dev@gmail.com>
// SPDX-FileCopyrightText: 2012 Sven Langkamp <sven.langkamp@gmail.com>
//
// SPDX-License-Identifier: GPL-2.0-or-later

//! Port of Krita's auto-brush mask generators: `KisCircleMaskGenerator` (id "default") and
//! `KisGaussCircleMaskGenerator` (id "gauss", see `krita_gauss_mask`).
//!
//! Krita stores *transparency* (0 = opaque, 255 = clear) and the alpha is `255 - transparency`.
//! All geometry here is in brush-local pixel units, with the ellipse centred on the origin.

use super::krita_gauss_mask::KritaGaussMask;

/// Which Krita mask generator shapes the auto-brush edge.
/// `Circle` is `KisCircleMaskGenerator` (id "default"); `Gauss` is `KisGaussCircleMaskGenerator` (id "gauss").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoMaskShape {
    #[default]
    Circle,
    Gauss,
}

/// Supersampling grid size per axis (Krita `shouldSupersample` / `shouldSupersample6x6`).
///
/// Only anti-aliased dabs under 10 px on either axis are supersampled (3x3). Dabs under 1 px
/// use 6x6. Krita does this to smooth dashed strokes made of tiny dabs.
pub fn supersample_factor(width: f32, height: f32, antialias: bool) -> usize {
    if !antialias {
        1
    } else if width < 1.0 || height < 1.0 {
        6
    } else if width < 10.0 || height < 10.0 {
        3
    } else {
        1
    }
}

/// Krita `norme`: the squared norm `x² + y²`, with no square root.
fn squared_norm(x: f32, y: f32) -> f32 {
    x * x + y * y
}

/// Krita `xfadecoef` / `yfadecoef`: `2 / (fade * extent)`, or 1 when there is no fade.
/// `extent` is always >= 1 (see `KritaCircleMask::new`), so the division is safe when fade > 0.
fn fade_coefficient(fade: f32, extent: f32) -> f32 {
    if fade <= 0.0 {
        1.0
    } else {
        2.0 / (fade * extent)
    }
}

/// Softness is clamped to [0, 1]. NaN is treated as 0 (hard edge).
pub(super) fn clamp_softness(softness: f32) -> f32 {
    if softness.is_nan() {
        0.0
    } else {
        softness.clamp(0.0, 1.0)
    }
}

/// The per-dab constants of `KritaCircleMask`, as plain values. See `KritaCircleMask::coefficients`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CircleMaskCoefficients {
    pub empty: bool,
    pub antialias: bool,
    /// Supersampling grid per axis (1, 3 or 6).
    pub supersample: usize,
    pub x_coef: f32,
    pub y_coef: f32,
    pub x_fade_coef: f32,
    pub y_fade_coef: f32,
    pub cos_a: f32,
    pub sin_a: f32,
}

/// Falloff parameters for one auto-brush dab.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KritaCircleMask {
    /// Full ellipse width in pixels, `w = 2 * radius`. Krita does not floor it: a 0.5 px dab stays 0.5 px.
    width: f32,
    /// Full ellipse height in pixels, `h = w * aspect_ratio`.
    height: f32,
    antialias: bool,
    /// True when the width is zero, negative or not finite. Such a dab paints nothing (Krita `isEmpty`).
    empty: bool,
    /// Krita `xcoef` / `ycoef`: pixel offset to normalised ellipse space, `2 / w` and `2 / h`.
    x_coef: f32,
    y_coef: f32,
    /// Krita `xfadecoef` / `yfadecoef`. Krita also multiplies these by a softness scalar; that
    /// step is not ported yet (see docs/krita-parity.md).
    x_fade_coef: f32,
    y_fade_coef: f32,
    cos_a: f32,
    sin_a: f32,
}

impl KritaCircleMask {
    /// Builds the falloff for a dab of `radius` pixels, with `softness` in [0, 1] (1 = fully soft).
    /// `fade = 1 - softness` is the fraction of the radius that stays opaque.
    pub fn new(
        radius: f32,
        aspect_ratio: f32,
        angle_rad: f32,
        softness: f32,
        antialias: bool,
    ) -> Self {
        let width = 2.0 * radius;
        let height = width * finite_aspect(aspect_ratio);
        let fade = 1.0 - clamp_softness(softness);
        let empty = !is_usable_extent(width);
        Self {
            width,
            height,
            antialias,
            empty,
            x_coef: if empty { 1.0 } else { 2.0 / width },
            y_coef: if empty { 1.0 } else { 2.0 / height },
            x_fade_coef: fade_coefficient(fade, width),
            y_fade_coef: fade_coefficient(fade, height),
            cos_a: angle_rad.cos(),
            sin_a: angle_rad.sin(),
        }
    }

    /// The constants `alpha_at_pixel` uses, for a GPU shader that evaluates the same falloff per pixel.
    /// Same formulas as `transparency_at` and `supersampled_alpha`; see those for the reasoning.
    pub fn coefficients(&self) -> CircleMaskCoefficients {
        CircleMaskCoefficients {
            empty: self.empty,
            antialias: self.antialias,
            supersample: self.supersample_factor(),
            x_coef: self.x_coef,
            y_coef: self.y_coef,
            x_fade_coef: self.x_fade_coef,
            y_fade_coef: self.y_fade_coef,
            cos_a: self.cos_a,
            sin_a: self.sin_a,
        }
    }

    /// Supersampling grid size per axis for this dab.
    pub fn supersample_factor(&self) -> usize {
        supersample_factor(self.width, self.height, self.antialias)
    }

    /// Alpha (255 = opaque) of the pixel whose centre is `(dx, dy)` from the dab centre, in
    /// canvas pixels. Sub-samples are averaged on the integer transparency, as Krita does.
    #[inline]
    pub fn alpha_at_pixel(&self, dx: f32, dy: f32) -> u8 {
        supersampled_alpha(dx, dy, self.supersample_factor(), self.cos_a, self.sin_a, |x, y| self.transparency_at(x, y))
    }

    /// Krita `valueAt`: integer transparency (0 = opaque, 255 = clear) at a brush-local point.
    ///
    /// With `n` the squared normalised distance and `nf` the fade-scaled distance:
    ///   n > 1          -> clear
    ///   nf <= 1        -> opaque
    ///   otherwise      -> 255 * n * (nf - 1) / (nf - n), truncated
    /// Because `n` and `nf` are both squared, this is linear in `x² + y²` along a ray.
    #[inline]
    fn transparency_at(&self, x_local: f32, y_local: f32) -> u8 {
        if self.empty {
            return 255;
        }
        let n = squared_norm(x_local * self.x_coef, y_local * self.y_coef);
        if n > 1.0 {
            return 255;
        }

        // Anti-aliasing pushes the fade outward by one pixel so the edge gets a 1 px ramp.
        let (fade_x, fade_y) = if self.antialias {
            (x_local.abs() + 1.0, y_local.abs() + 1.0)
        } else {
            (x_local, y_local)
        };
        let nf = squared_norm(fade_x * self.x_fade_coef, fade_y * self.y_fade_coef);
        if nf <= 1.0 {
            return 0;
        }

        // `nf - n` is positive for valid inputs. The guard covers rounding noise and NaN.
        let denominator = nf - n;
        if denominator.is_nan() || denominator <= 0.0 {
            return 255;
        }
        let transparency = 255.0 * n * (nf - 1.0) / denominator;
        transparency.clamp(0.0, 255.0) as u8
    }
}

/// Krita scalar supersampling: the sub-sample offset from the pixel centre, in pixels.
/// Krita's `kis_brush_mask_scalar_applicator.h` samples at `x + s / n` in mask space, while the
/// ellipse centre sits half a pixel further on. That leaves the offset from the pixel centre at
/// `s / n` (not centred). The port keeps this offset so edges match Krita.
fn sub_sample_offset(sample_x: usize, sample_y: usize, supersample: usize) -> (f32, f32) {
    let grid = supersample as f32;
    (sample_x as f32 / grid, sample_y as f32 / grid)
}

/// Krita scalar applicator loop: averages the integer transparency over a `supersample x supersample`
/// grid, then returns alpha (255 = opaque). `transparency_at` takes brush-local coordinates.
#[inline]
pub(super) fn supersampled_alpha(
    dx: f32,
    dy: f32,
    supersample: usize,
    cos_a: f32,
    sin_a: f32,
    transparency_at: impl Fn(f32, f32) -> u8,
) -> u8 {
    let sample_count = (supersample * supersample) as u32;
    let mut transparency_sum: u32 = 0;
    for sample_y in 0..supersample {
        for sample_x in 0..supersample {
            let (offset_x, offset_y) = sub_sample_offset(sample_x, sample_y, supersample);
            let (x_local, y_local) = rotate_to_local(cos_a, sin_a, dx + offset_x, dy + offset_y);
            transparency_sum += transparency_at(x_local, y_local) as u32;
        }
    }
    255 - (transparency_sum / sample_count) as u8
}

/// Rotates a canvas offset into brush-local space:
///   x_r = dx * cos(θ) + dy * sin(θ)
///   y_r = -dx * sin(θ) + dy * cos(θ)
pub(super) fn rotate_to_local(cos_a: f32, sin_a: f32, dx: f32, dy: f32) -> (f32, f32) {
    (dx * cos_a + dy * sin_a, -dx * sin_a + dy * cos_a)
}

/// A dab extent is usable when it is finite and positive. Anything else paints nothing.
pub(super) fn is_usable_extent(extent: f32) -> bool {
    extent.is_finite() && extent > 0.0
}

/// Krita aspect ratio clamped to [0.01, 1]. NaN becomes a round dab (1.0).
pub(super) fn finite_aspect(aspect_ratio: f32) -> f32 {
    if aspect_ratio.is_nan() {
        1.0
    } else {
        aspect_ratio.clamp(0.01, 1.0)
    }
}

/// Either Krita mask generator, chosen by the preset's `MaskGenerator` id.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AutoMask {
    Circle(KritaCircleMask),
    Gauss(KritaGaussMask),
}

impl AutoMask {
    /// Builds the mask generator for `shape`. Arguments are as in `KritaCircleMask::new`.
    pub fn new(shape: AutoMaskShape, radius: f32, aspect_ratio: f32, angle_rad: f32, softness: f32, antialias: bool) -> Self {
        match shape {
            AutoMaskShape::Circle => Self::Circle(KritaCircleMask::new(radius, aspect_ratio, angle_rad, softness, antialias)),
            AutoMaskShape::Gauss => Self::Gauss(KritaGaussMask::new(radius, aspect_ratio, angle_rad, softness, antialias)),
        }
    }

    /// Alpha (255 = opaque) at canvas offset `(dx, dy)` from the dab centre.
    #[inline]
    pub fn alpha_at_pixel(&self, dx: f32, dy: f32) -> u8 {
        match self {
            Self::Circle(mask) => mask.alpha_at_pixel(dx, dy),
            Self::Gauss(mask) => mask.alpha_at_pixel(dx, dy),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn circle(radius: f32, softness: f32, antialias: bool) -> KritaCircleMask {
        KritaCircleMask::new(radius, 1.0, 0.0, softness, antialias)
    }

    #[test]
    fn falloff_point_matches_krita_formula() {
        // Diameter 20, softness 0.5, no AA: n = 0.5625, nf = 2.25, transparency = 106.25 -> 106.
        let mask = circle(10.0, 0.5, false);
        assert_eq!(mask.alpha_at_pixel(7.5, 0.0), 149);
    }

    #[test]
    fn falloff_is_linear_in_squared_distance() {
        // Closed form for no AA: transparency = 255 * a² * (b² t - 1) / (b² - a²), t = x².
        let mask = circle(10.0, 0.5, false);
        let a2 = (2.0_f32 / 20.0).powi(2);
        let b2 = (2.0_f32 / (0.5 * 20.0)).powi(2);
        for step in 0..=20 {
            let x = 5.0 + step as f32 * 0.25;
            let expected = (255.0 * a2 * (b2 * x * x - 1.0) / (b2 - a2)) as u8;
            assert_eq!(255 - mask.alpha_at_pixel(x, 0.0), expected, "x = {x}");
        }
    }

    #[test]
    fn centre_is_opaque() {
        let mask = circle(10.0, 0.5, false);
        assert_eq!(mask.alpha_at_pixel(0.0, 0.0), 255);
    }

    #[test]
    fn outside_radius_is_clear() {
        let mask = circle(10.0, 0.5, false);
        assert_eq!(mask.alpha_at_pixel(10.5, 0.0), 0);
        assert_eq!(mask.alpha_at_pixel(0.0, 11.0), 0);
        assert_eq!(mask.alpha_at_pixel(7.5, 7.5), 0);
    }

    #[test]
    fn zero_softness_without_aa_is_binary() {
        let mask = circle(10.0, 0.0, false);
        for x_step in -24..=24 {
            for y_step in -24..=24 {
                let dx = x_step as f32 * 0.43;
                let dy = y_step as f32 * 0.43;
                let alpha = mask.alpha_at_pixel(dx, dy);
                assert!(alpha == 0 || alpha == 255, "({dx}, {dy}) gave {alpha}");
            }
        }
    }

    #[test]
    fn zero_softness_without_aa_splits_at_radius() {
        let mask = circle(10.0, 0.0, false);
        assert_eq!(mask.alpha_at_pixel(9.5, 0.0), 255);
        assert_eq!(mask.alpha_at_pixel(10.5, 0.0), 0);
    }

    #[test]
    fn transparency_grows_outward() {
        let mask = circle(10.0, 0.5, false);
        let mut previous_alpha = 255;
        for step in 0..=21 {
            let x = 5.0 + step as f32 * 0.25;
            let alpha = mask.alpha_at_pixel(x, 0.0);
            assert!(alpha <= previous_alpha, "alpha rose at x = {x}");
            previous_alpha = alpha;
        }
    }

    #[test]
    fn rotation_maps_canvas_y_onto_local_x() {
        // With 90° rotation, canvas (0, 7.5) lands at local (7.5, 0), the same point as unrotated (7.5, 0).
        let rotated = KritaCircleMask::new(10.0, 1.0, std::f32::consts::FRAC_PI_2, 0.5, false);
        assert_eq!(rotated.alpha_at_pixel(0.0, 7.5), 149);
    }

    #[test]
    fn supersample_factor_by_size_and_antialias() {
        assert_eq!(supersample_factor(0.5, 0.5, false), 1);
        assert_eq!(supersample_factor(20.0, 20.0, true), 1);
        assert_eq!(supersample_factor(8.0, 20.0, true), 3);
        assert_eq!(supersample_factor(20.0, 8.0, true), 3);
        assert_eq!(supersample_factor(0.5, 5.0, true), 6);
        assert_eq!(supersample_factor(5.0, 0.5, true), 6);
        assert_eq!(supersample_factor(f32::NAN, f32::NAN, true), 1);
    }

    #[test]
    fn small_aa_dab_uses_three_by_three_average() {
        let mask = circle(2.0, 0.5, true);
        assert_eq!(mask.supersample_factor(), 3);
        let (dx, dy) = (1.5, 0.5);
        let mut sum: u32 = 0;
        for sample_y in 0..3 {
            for sample_x in 0..3 {
                let (ox, oy) = sub_sample_offset(sample_x, sample_y, 3);
                let (xl, yl) = rotate_to_local(mask.cos_a, mask.sin_a, dx + ox, dy + oy);
                sum += mask.transparency_at(xl, yl) as u32;
            }
        }
        assert_eq!(mask.alpha_at_pixel(dx, dy), 255 - (sum / 9) as u8);
    }

    #[test]
    fn sub_pixel_dab_keeps_its_own_size() {
        // Krita does not floor the ellipse at 1 px: a 0.5 px hard dab covers |x| <= 0.25 only.
        let mask = circle(0.25, 0.0, false);
        assert_eq!(mask.alpha_at_pixel(0.2, 0.0), 255);
        assert_eq!(mask.alpha_at_pixel(0.3, 0.0), 0);
    }

    #[test]
    fn krita_scalar_grid_offsets_are_s_over_n() {
        // Krita scalar applicator: sub-sample at x + s/n, so the offset from the pixel centre is s/n.
        assert_eq!(sub_sample_offset(0, 0, 3), (0.0, 0.0));
        assert_eq!(sub_sample_offset(1, 2, 3), (1.0 / 3.0, 2.0 / 3.0));
        assert_eq!(sub_sample_offset(0, 0, 1), (0.0, 0.0));
    }

    #[test]
    fn auto_mask_dispatches_to_the_chosen_shape() {
        let circle_mask = AutoMask::new(AutoMaskShape::Circle, 10.0, 1.0, 0.0, 0.5, false);
        let gauss_mask = AutoMask::new(AutoMaskShape::Gauss, 10.0, 1.0, 0.0, 0.5, false);
        assert!(matches!(circle_mask, AutoMask::Circle(_)));
        assert!(matches!(gauss_mask, AutoMask::Gauss(_)));
        assert_eq!(circle_mask.alpha_at_pixel(0.0, 0.0), 255);
        // Gauss at 9.5 px is 251 transparency (alpha 4), while the circle is clear beyond 10 px only.
        assert_eq!(gauss_mask.alpha_at_pixel(9.5, 0.0), 4);
    }

    #[test]
    fn zero_and_negative_radius_do_not_panic() {
        for radius in [0.0_f32, -3.0, f32::NAN] {
            let mask = circle(radius, 0.5, true);
            assert_eq!(mask.alpha_at_pixel(100.0, 100.0), 0, "radius {radius}");
            let _ = mask.alpha_at_pixel(0.0, 0.0);
        }
    }

    #[test]
    fn zero_aspect_does_not_panic() {
        let mask = KritaCircleMask::new(10.0, 0.0, 0.0, 0.5, true);
        assert_eq!(mask.alpha_at_pixel(100.0, 0.0), 0);
        assert_eq!(mask.alpha_at_pixel(0.0, 100.0), 0);
    }

    #[test]
    fn out_of_range_softness_does_not_panic() {
        for softness in [-1.0_f32, 2.0, f32::NAN, f32::INFINITY] {
            for antialias in [false, true] {
                let mask = circle(10.0, softness, antialias);
                assert_eq!(mask.alpha_at_pixel(0.0, 0.0), 255, "softness {softness}");
                assert_eq!(mask.alpha_at_pixel(100.0, 0.0), 0, "softness {softness}");
            }
        }
    }
}
