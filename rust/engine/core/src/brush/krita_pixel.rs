//! Krita-style Pixel brush settings.
//!
//! Field names mirror Krita's Pixel engine vocabulary (size, spacing, hardness,
//! flow, opacity). This module only translates those settings into the engine's
//! [`BrushConfig`]. It does not rasterize anything itself.
//!
//! Known gap: the dab falloff is still the existing linear softness curve. It has
//! not yet been compared against Krita's hardness curve.

use crate::brush::config::BrushConfig;

/// Smallest spacing (fraction of diameter) accepted. Prevents an infinite dab loop.
pub const MIN_SPACING_FRACTION: f32 = 0.01;

/// Krita-style Pixel engine settings in Krita's units.
#[derive(Debug, Clone, PartialEq)]
pub struct KritaPixelSettings {
    /// Brush diameter in canvas pixels at full pressure.
    pub size_px: f32,
    /// Dab spacing as a fraction of size (Krita default is about 0.1).
    pub spacing_fraction: f32,
    /// Edge hardness in `[0.0, 1.0]`. 1.0 is a crisp edge, 0.0 is the softest edge.
    pub hardness: f32,
    /// Flow per dab in `[0.0, 1.0]`.
    pub flow: f32,
    /// Overall opacity in `[0.0, 1.0]`.
    pub opacity: f32,
}

impl Default for KritaPixelSettings {
    fn default() -> Self {
        Self {
            size_px: 40.0,
            spacing_fraction: 0.1,
            hardness: 1.0,
            flow: 1.0,
            opacity: 1.0,
        }
    }
}

/// Converts Krita hardness to the engine's softness (`softness = 1 - hardness`).
///
/// Input is clamped to `[0.0, 1.0]` so out-of-range UI values never reach the rasterizer.
pub fn hardness_to_softness(hardness: f32) -> f32 {
    1.0 - hardness.clamp(0.0, 1.0)
}

/// Clamps spacing so it is always positive and never smaller than [`MIN_SPACING_FRACTION`].
pub fn clamp_spacing_fraction(spacing_fraction: f32) -> f32 {
    spacing_fraction.max(MIN_SPACING_FRACTION)
}

/// Clamps size so a dab always has at least one pixel of diameter.
pub fn clamp_size_px(size_px: f32) -> f32 {
    size_px.max(1.0)
}

impl KritaPixelSettings {
    /// Builds the engine [`BrushConfig`] from these settings.
    ///
    /// Fields that Krita sets elsewhere (color, blend mode, texture, dynamics)
    /// keep the [`BrushConfig::default`] values here and are set by the caller.
    pub fn to_brush_config(&self) -> BrushConfig {
        BrushConfig {
            diameter: clamp_size_px(self.size_px),
            spacing: clamp_spacing_fraction(self.spacing_fraction),
            softness: hardness_to_softness(self.hardness),
            flow: self.flow.clamp(0.0, 1.0),
            opacity: self.opacity.clamp(0.0, 1.0),
            ..BrushConfig::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardness_one_is_crisp_edge() {
        assert_eq!(hardness_to_softness(1.0), 0.0);
    }

    #[test]
    fn hardness_zero_is_softest_edge() {
        assert_eq!(hardness_to_softness(0.0), 1.0);
    }

    #[test]
    fn hardness_outside_range_is_clamped() {
        assert_eq!(hardness_to_softness(2.5), 0.0);
        assert_eq!(hardness_to_softness(-1.0), 1.0);
    }

    #[test]
    fn spacing_zero_and_negative_are_clamped_to_minimum() {
        assert_eq!(clamp_spacing_fraction(0.0), MIN_SPACING_FRACTION);
        assert_eq!(clamp_spacing_fraction(-0.5), MIN_SPACING_FRACTION);
    }

    #[test]
    fn size_below_one_pixel_is_clamped() {
        assert_eq!(clamp_size_px(0.0), 1.0);
        assert_eq!(clamp_size_px(-10.0), 1.0);
    }

    #[test]
    fn to_brush_config_maps_krita_fields() {
        let settings = KritaPixelSettings {
            size_px: 24.0,
            spacing_fraction: 0.2,
            hardness: 0.25,
            flow: 0.5,
            opacity: 0.75,
        };
        let config = settings.to_brush_config();
        assert_eq!(config.diameter, 24.0);
        assert_eq!(config.spacing, 0.2);
        assert!((config.softness - 0.75).abs() < 1e-6);
        assert_eq!(config.flow, 0.5);
        assert_eq!(config.opacity, 0.75);
    }

    #[test]
    fn to_brush_config_clamps_invalid_values() {
        let settings = KritaPixelSettings {
            size_px: -5.0,
            spacing_fraction: 0.0,
            hardness: 3.0,
            flow: 2.0,
            opacity: -1.0,
        };
        let config = settings.to_brush_config();
        assert_eq!(config.diameter, 1.0);
        assert_eq!(config.spacing, MIN_SPACING_FRACTION);
        assert_eq!(config.softness, 0.0);
        assert_eq!(config.flow, 1.0);
        assert_eq!(config.opacity, 0.0);
    }

    #[test]
    fn default_settings_produce_valid_config() {
        let config = KritaPixelSettings::default().to_brush_config();
        assert!(config.diameter >= 1.0);
        assert!(config.spacing >= MIN_SPACING_FRACTION);
        assert!((0.0..=1.0).contains(&config.softness));
    }
}
