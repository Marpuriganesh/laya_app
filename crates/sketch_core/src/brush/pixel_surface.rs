//! Pixel access shared by the brush blitter, wash mode and engine dab paths.
//!
//! `CanvasView` (flat buffer) and `TiledCanvas` (sparse 64x64 tiles) both implement this,
//! so the same dab math paints either one. Coordinates are checked by the caller.

/// RGBA8 pixel read/write for a canvas-sized surface.
pub trait PixelSurface {
    /// Width in pixels.
    fn surface_width(&self) -> u32;
    /// Height in pixels.
    fn surface_height(&self) -> u32;
    /// RGBA at (x, y). Caller guarantees `x < surface_width()` and `y < surface_height()`.
    fn read_pixel(&self, x: u32, y: u32) -> [u8; 4];
    /// Writes RGBA at (x, y). Caller guarantees the coordinate is in bounds.
    fn write_pixel(&mut self, x: u32, y: u32, color: [u8; 4]);
}

#[cfg(test)]
mod tests {
    use super::PixelSurface;
    use crate::brush::canvas::CanvasView;
    use crate::brush::config::{BrushConfig, PaintingMode};
    use crate::brush::engine::PixelBrushEngine;
    use crate::brush::tiled_canvas::TiledCanvas;
    use crate::brush::tip::{BrushTipType, PredefinedTipData};
    use crate::brush::texture::{PatternData, TextureConfig};
    use crate::brush::ColorBlendMode;
    use crate::stroke::StrokeEvent;
    use std::sync::Arc;

    const SIZE: u32 = 200;

    /// Paints one stroke across a tile boundary (x 30..170, y crossing 64 and 128) into `canvas`.
    fn paint_stroke(config: BrushConfig, alpha_locked: bool, canvas: &mut impl PixelSurface) {
        let mut engine = PixelBrushEngine::new(config);
        engine.alpha_locked = alpha_locked;
        engine.begin_stroke(StrokeEvent::new(30.0, 60.0, 1.0, 0.0), canvas);
        for step in 1..=40 {
            let x = 30.0 + step as f32 * 3.5;
            let y = 60.0 + (step as f32 * 0.2).sin() * 60.0;
            engine.paint_to(StrokeEvent::new(x, y, 1.0, step as f32 * 0.01), canvas);
        }
        engine.finish_stroke(canvas);
    }

    /// Paints the same stroke into a flat `CanvasView` and a `TiledCanvas` and asserts identical pixels.
    /// The base canvas is a layer that already holds some ink, so blends see a non-empty destination.
    fn assert_same_pixels(label: &str, config: BrushConfig, alpha_locked: bool) {
        let base = [40u8, 90, 200, 180];
        let mut flat = CanvasView::with_color(SIZE, SIZE, [0, 0, 0, 0]);
        let mut tiled = TiledCanvas::new(SIZE, SIZE);
        for y in 0..SIZE {
            for x in (0..SIZE).step_by(7) {
                flat.write_pixel(x, y, base);
                tiled.write_pixel(x, y, base);
            }
        }
        let before_stroke = flat.buffer.clone();
        paint_stroke(config.clone(), alpha_locked, &mut flat);
        assert_ne!(flat.buffer, before_stroke, "{label}: stroke should change pixels");
        paint_stroke(config, alpha_locked, &mut tiled);
        assert_eq!(tiled.to_flat().buffer, flat.buffer, "{label}: tiled and flat pixels differ");
    }

    fn base_config() -> BrushConfig {
        BrushConfig { diameter: 24.0, spacing: 0.15, softness: 0.4, antialias: true, color: [200, 30, 60, 255], ..BrushConfig::default() }
    }

    #[test]
    fn normal_stroke_matches_flat_canvas() {
        assert_same_pixels("normal", base_config(), false);
    }

    #[test]
    fn erase_stroke_matches_flat_canvas() {
        let config = BrushConfig { blend_mode: ColorBlendMode::Erase, ..base_config() };
        assert_same_pixels("erase", config, false);
    }

    #[test]
    fn alpha_locked_stroke_matches_flat_canvas() {
        assert_same_pixels("alpha lock", base_config(), true);
    }

    #[test]
    fn multiply_stroke_matches_flat_canvas() {
        let config = BrushConfig { blend_mode: ColorBlendMode::Multiply, ..base_config() };
        assert_same_pixels("multiply", config, false);
        assert_same_pixels("multiply alpha lock", base_config_with_blend(ColorBlendMode::Multiply), true);
    }

    fn base_config_with_blend(blend_mode: ColorBlendMode) -> BrushConfig {
        BrushConfig { blend_mode, ..base_config() }
    }

    #[test]
    fn wash_stroke_matches_flat_canvas() {
        let config = BrushConfig { painting_mode: PaintingMode::Wash, opacity: 0.5, ..base_config() };
        assert_same_pixels("wash", config, false);
    }

    #[test]
    fn predefined_mask_tip_matches_flat_canvas() {
        let (w, h) = (12u32, 12u32);
        let mask: Vec<u8> = (0..w * h).map(|i| ((i * 37) % 256) as u8).collect();
        let tip_data = PredefinedTipData { width: w, height: h, mask, color_data: None };
        let tip_type = BrushTipType::Predefined { tip_data: Arc::new(tip_data), scale: 1.0, angle_radians: 0.3 };
        let config = BrushConfig { tip_type, ..base_config() };
        assert_same_pixels("mask tip", config, false);
    }

    #[test]
    fn texture_stroke_matches_flat_canvas() {
        let pattern = PatternData::from_grayscale(8, 8, (0..64).map(|i| (i * 53 % 256) as u8).collect());
        let texture = TextureConfig { pattern: Arc::new(pattern), ..TextureConfig::default() };
        let config = BrushConfig { texture: Some(texture), ..base_config() };
        assert_same_pixels("texture", config, false);
    }
}
