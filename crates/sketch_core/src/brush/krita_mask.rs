// SPDX-FileCopyrightText: 2004, 2007-2009 Cyrille Berger <cberger@cberger.net>
// SPDX-FileCopyrightText: 2010 Lukáš Tvrdý <lukast.dev@gmail.com>
// SPDX-FileCopyrightText: 2012 Sven Langkamp <sven.langkamp@gmail.com>
//
// SPDX-License-Identifier: GPL-2.0-or-later

//! Port of Krita's `KisCircleMaskGenerator` edge falloff for auto-brush dabs.
//!
//! Krita stores *transparency* (0 = opaque, 255 = clear) and the alpha is `255 - transparency`.
//! All geometry here is in brush-local pixel units, with the ellipse centred on the origin.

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
fn clamp_softness(softness: f32) -> f32 {
    if softness.is_nan() {
        0.0
    } else {
        softness.clamp(0.0, 1.0)
    }
}

/// Falloff parameters for one auto-brush dab.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KritaCircleMask {
    /// Full ellipse width in pixels, `w = 2 * radius` (radius clamped to >= 0.5).
    width: f32,
    /// Full ellipse height in pixels, `h = w * aspect_ratio` (at least 1 px).
    height: f32,
    antialias: bool,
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
        let width = 2.0 * radius.max(0.5);
        // `max` also replaces a NaN aspect with the 1 px minimum.
        let height = (width * aspect_ratio.clamp(0.01, 1.0)).max(1.0);
        let fade = 1.0 - clamp_softness(softness);
        Self {
            width,
            height,
            antialias,
            x_coef: 2.0 / width,
            y_coef: 2.0 / height,
            x_fade_coef: fade_coefficient(fade, width),
            y_fade_coef: fade_coefficient(fade, height),
            cos_a: angle_rad.cos(),
            sin_a: angle_rad.sin(),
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
        let supersample = self.supersample_factor();
        let sample_count = supersample * supersample;
        let mut transparency_sum: u32 = 0;
        for sample_y in 0..supersample {
            for sample_x in 0..supersample {
                let (offset_x, offset_y) = sub_sample_offset(sample_x, sample_y, supersample);
                let (x_local, y_local) = self.rotate_to_local(dx + offset_x, dy + offset_y);
                transparency_sum += self.transparency_at(x_local, y_local) as u32;
            }
        }
        let transparency = transparency_sum / sample_count as u32;
        255 - transparency as u8
    }

    /// Rotates a canvas offset into brush-local space:
    ///   x_r = dx * cos(θ) + dy * sin(θ)
    ///   y_r = -dx * sin(θ) + dy * cos(θ)
    fn rotate_to_local(&self, dx: f32, dy: f32) -> (f32, f32) {
        (
            dx * self.cos_a + dy * self.sin_a,
            -dx * self.sin_a + dy * self.cos_a,
        )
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

/// Offset of sub-sample `(sample_x, sample_y)` from the pixel centre, in pixels.
/// Sub-samples sit at the centres of an `supersample x supersample` grid: `(s + 0.5) / n - 0.5`.
fn sub_sample_offset(sample_x: usize, sample_y: usize, supersample: usize) -> (f32, f32) {
    let grid = supersample as f32;
    (
        (sample_x as f32 + 0.5) / grid - 0.5,
        (sample_y as f32 + 0.5) / grid - 0.5,
    )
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
                let (xl, yl) = mask.rotate_to_local(dx + ox, dy + oy);
                sum += mask.transparency_at(xl, yl) as u32;
            }
        }
        assert_eq!(mask.alpha_at_pixel(dx, dy), 255 - (sum / 9) as u8);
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
