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
    /// Updates `count` pixels of row `y` starting at column `x`. For each pixel, `update(index, current)`
    /// gets the pixel's position in the span (0-based) and its current RGBA, and returns the RGBA to
    /// store, or None to leave it. Caller guarantees the span is in bounds.
    /// Same result as read/write per pixel; a tiled surface can look up each tile once per run.
    fn update_row(&mut self, x: u32, y: u32, count: u32, update: impl FnMut(usize, [u8; 4]) -> Option<[u8; 4]>);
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

    /// Applies the same row updates to a flat and a tiled canvas and asserts they match pixel for pixel.
    fn assert_update_row_matches(tiled: &mut TiledCanvas, flat: &mut CanvasView, x: u32, y: u32, count: u32) {
        let update = |index: usize, current: [u8; 4]| {
            // Changes every other pixel; writes the default on some pixels to exercise unallocated tiles.
            (index % 2 == 0).then(|| if index % 5 == 0 { [0, 0, 0, 0] } else { [index as u8, current[1], 9, 255] })
        };
        tiled.update_row(x, y, count, update);
        flat.update_row(x, y, count, update);
    }

    #[test]
    fn update_row_matches_flat_across_tile_edges() {
        let (w, h) = (200u32, 130u32);
        let mut tiled = TiledCanvas::new(w, h);
        let mut flat = CanvasView::with_color(w, h, [0, 0, 0, 0]);
        for &(x, y, count) in &[(0u32, 0u32, 200u32), (60, 64, 10), (63, 65, 2), (120, 128, 80), (5, 5, 1)] {
            assert_update_row_matches(&mut tiled, &mut flat, x, y, count);
        }
        assert_eq!(tiled.to_flat(), flat);
    }

    #[test]
    fn update_row_default_writes_do_not_allocate_tiles() {
        let mut tiled = TiledCanvas::new(200, 200);
        tiled.update_row(0, 0, 200, |_, _| Some([0, 0, 0, 0]));
        assert_eq!(tiled.allocated_tile_count(), 0);
        tiled.update_row(0, 0, 200, |_, _| None);
        assert_eq!(tiled.allocated_tile_count(), 0, "unchanged pixels allocate nothing");
    }

    #[test]
    fn update_row_zero_count_and_edge_span_are_handled() {
        let (w, h) = (100u32, 70u32);
        let mut tiled = TiledCanvas::new(w, h);
        let mut flat = CanvasView::with_color(w, h, [0, 0, 0, 0]);
        assert_update_row_matches(&mut tiled, &mut flat, 0, 0, 0);
        assert_eq!(tiled.allocated_tile_count(), 0, "zero-length span changes nothing");
        assert_update_row_matches(&mut tiled, &mut flat, w - 3, h - 1, 3);
        assert_eq!(tiled.to_flat(), flat);
    }

    #[test]
    fn update_row_callback_gets_span_index_and_current_color() {
        let mut tiled = TiledCanvas::new(130, 10);
        tiled.set_pixel(65, 2, [7, 7, 7, 7]);
        let mut seen = Vec::new();
        tiled.update_row(63, 2, 4, |index, current| {
            seen.push((index, current));
            None
        });
        assert_eq!(seen, vec![(0, [0, 0, 0, 0]), (1, [0, 0, 0, 0]), (2, [7, 7, 7, 7]), (3, [0, 0, 0, 0])]);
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
