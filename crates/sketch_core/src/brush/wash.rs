//! Krita "Wash" painting mode (`PaintOpAction` 2): one stroke, one opacity cap.
//!
//! Krita paints a wash stroke into a temporary target, then merges that target onto the
//! layer once at the stroke opacity (`KisIndirectPaintingSupport`, `KisResourcesSnapshot::needsIndirectPainting`).
//! Each dab adds its flow to a per-pixel stroke coverage that approaches the stroke
//! opacity, but never passes it, so overlapping dabs cannot build up past the cap.
//!
//! Here the coverage lives in a buffer for the stroke. The canvas pixel is always rebuilt
//! from the pixel it had before the stroke (`original`) and the coverage, so the canvas
//! is correct after every dab and nothing has to be flushed at release.
//!
//! This is visually close to Krita, not pixel-exact: Krita's alpha-darken `averageOpacity`
//! path (`KoCompositeOpAlphaDarken.h`) is simplified to "move toward the cap by the dab alpha".

use crate::brush::blend::composite_pixel;
use crate::brush::canvas::CanvasView;
use crate::brush::rect::Rect;
use crate::brush::ColorBlendMode;

/// Per-stroke buffers over `bounds`, a canvas-space rectangle. Empty until the first dab lands.
#[derive(Debug, Clone)]
pub struct WashStroke {
    bounds: Rect,
    /// Canvas RGBA before this stroke touched it, row-major over `bounds`.
    original: Vec<[u8; 4]>,
    /// Stroke coverage in `[0, 1]`, row-major over `bounds`. Never above the stroke opacity.
    coverage: Vec<f32>,
}

/// Dab alpha for one pixel: the mask value (0..255) times the per-dab alpha, in `[0, 1]`.
fn dab_coverage_step(mask_value: u8, dab_alpha: f32) -> f32 {
    (mask_value as f32 / 255.0 * dab_alpha).clamp(0.0, 1.0)
}

/// Moves coverage toward `cap` by `step`. The result is never above `cap`, and a coverage
/// already at or above the cap is left alone (Krita's "opacity caps the stroke").
pub fn accumulate_coverage(coverage: f32, step: f32, cap: f32) -> f32 {
    if coverage >= cap {
        return coverage;
    }
    let step = step.clamp(0.0, 1.0);
    (coverage + (cap - coverage) * step).min(cap)
}

impl Default for WashStroke {
    fn default() -> Self {
        Self { bounds: Rect::new(0, 0, 0, 0), original: Vec::new(), coverage: Vec::new() }
    }
}

impl WashStroke {
    /// Forgets the previous stroke. Call at stroke start.
    pub fn clear(&mut self) {
        self.bounds = Rect::new(0, 0, 0, 0);
        self.original.clear();
        self.coverage.clear();
    }

    /// Index of canvas pixel `(x, y)` in the buffers. Caller guarantees it lies in `bounds`.
    fn index(&self, x: i32, y: i32) -> usize {
        ((y - self.bounds.y) as usize) * (self.bounds.w as usize) + (x - self.bounds.x) as usize
    }

    /// Makes the buffers cover `wanted` (already clipped to the canvas). Grows with a margin of half the
    /// new size, so a stroke that keeps going reallocates only a few times, not once per dab.
    fn cover(&mut self, canvas: &CanvasView, wanted: Rect) {
        if self.bounds.w > 0 && self.contains(&wanted) {
            return;
        }
        let union = if self.bounds.w > 0 { self.bounds.expand_to_include(Some(&wanted)) } else { wanted };
        let grown = pad_and_clip(union, canvas.width as i32, canvas.height as i32);
        let mut next = WashStroke {
            bounds: grown,
            original: vec![[0; 4]; (grown.w * grown.h) as usize],
            coverage: vec![0.0; (grown.w * grown.h) as usize],
        };
        for y in grown.y..grown.y + grown.h {
            for x in grown.x..grown.x + grown.w {
                let canvas_index = (y as usize * canvas.width as usize + x as usize) * 4;
                let pixel = [canvas.buffer[canvas_index], canvas.buffer[canvas_index + 1], canvas.buffer[canvas_index + 2], canvas.buffer[canvas_index + 3]];
                let next_index = next.index(x, y);
                next.original[next_index] = pixel;
            }
        }
        // Pixels already covered: the canvas holds stroke output there, so take the saved originals.
        for y in self.bounds.y..self.bounds.y + self.bounds.h {
            for x in self.bounds.x..self.bounds.x + self.bounds.w {
                let old_index = self.index(x, y);
                let next_index = next.index(x, y);
                next.original[next_index] = self.original[old_index];
                next.coverage[next_index] = self.coverage[old_index];
            }
        }
        *self = next;
    }

    fn contains(&self, rect: &Rect) -> bool {
        rect.x >= self.bounds.x
            && rect.y >= self.bounds.y
            && rect.x + rect.w <= self.bounds.x + self.bounds.w
            && rect.y + rect.h <= self.bounds.y + self.bounds.h
    }

    /// Paints one dab in wash mode. `dab_alpha` is the per-dab flow (flow x dynamics, no master opacity);
    /// `stroke_opacity` is the cap for the whole stroke. Returns the canvas rect touched, or `None` when
    /// the dab is off the canvas.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_dab(
        &mut self,
        canvas: &mut CanvasView,
        dab_mask: &[u8],
        dab_w: usize,
        dab_h: usize,
        dest_x: i32,
        dest_y: i32,
        color: [u8; 4],
        dab_alpha: f32,
        stroke_opacity: f32,
        mode: ColorBlendMode,
        alpha_locked: bool,
    ) -> Option<Rect> {
        let clipped = clip_to_canvas(&Rect::new(dest_x, dest_y, dab_w as i32, dab_h as i32), canvas.width as i32, canvas.height as i32)?;
        self.cover(canvas, clipped);
        let cap = stroke_opacity.clamp(0.0, 1.0);
        for y in clipped.y..clipped.y + clipped.h {
            for x in clipped.x..clipped.x + clipped.w {
                let mask_value = dab_mask[(y - dest_y) as usize * dab_w + (x - dest_x) as usize];
                let step = dab_coverage_step(mask_value, dab_alpha);
                if step <= 0.0 {
                    continue;
                }
                let index = self.index(x, y);
                let coverage = accumulate_coverage(self.coverage[index], step, cap);
                self.coverage[index] = coverage;
                let out = wash_pixel(self.original[index], color, coverage, mode, alpha_locked);
                let canvas_index = (y as usize * canvas.width as usize + x as usize) * 4;
                canvas.buffer[canvas_index..canvas_index + 4].copy_from_slice(&out);
            }
        }
        Some(clipped)
    }
}

/// The canvas pixel for `original` with the stroke `coverage` applied once.
/// Alpha lock keeps the original alpha, and transparent pixels stay as they were.
fn wash_pixel(original: [u8; 4], color: [u8; 4], coverage: f32, mode: ColorBlendMode, alpha_locked: bool) -> [u8; 4] {
    if alpha_locked {
        if original[3] == 0 {
            return original;
        }
        let painted = composite_pixel(original, color, coverage, mode);
        return [painted[0], painted[1], painted[2], original[3]];
    }
    composite_pixel(original, color, coverage, mode)
}

/// Grows `rect` by half its size on each side, then clips to the `width` x `height` canvas.
fn pad_and_clip(rect: Rect, width: i32, height: i32) -> Rect {
    let pad_x = rect.w / 2;
    let pad_y = rect.h / 2;
    let x0 = (rect.x - pad_x).max(0);
    let y0 = (rect.y - pad_y).max(0);
    let x1 = (rect.x + rect.w + pad_x).min(width);
    let y1 = (rect.y + rect.h + pad_y).min(height);
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// Intersects `rect` with the canvas. `None` when nothing is left.
fn clip_to_canvas(rect: &Rect, width: i32, height: i32) -> Option<Rect> {
    let x0 = rect.x.max(0);
    let y0 = rect.y.max(0);
    let x1 = (rect.x + rect.w).min(width);
    let y1 = (rect.y + rect.h).min(height);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white_canvas(size: u32) -> CanvasView {
        CanvasView::with_color(size, size, [255, 255, 255, 255])
    }

    fn pixel(canvas: &CanvasView, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * canvas.width as usize + x as usize) * 4;
        [canvas.buffer[i], canvas.buffer[i + 1], canvas.buffer[i + 2], canvas.buffer[i + 3]]
    }

    const BLACK: [u8; 4] = [0, 0, 0, 255];

    #[test]
    fn accumulate_moves_toward_cap_and_never_passes_it() {
        assert_eq!(accumulate_coverage(0.0, 1.0, 0.5), 0.5);
        assert!((accumulate_coverage(0.0, 0.5, 1.0) - 0.5).abs() < 1e-6);
        assert_eq!(accumulate_coverage(0.5, 0.9, 0.5), 0.5, "at the cap nothing changes");
        assert_eq!(accumulate_coverage(0.8, 0.9, 0.5), 0.8, "above the cap nothing is reduced");
    }

    #[test]
    fn accumulate_zero_step_or_zero_cap_adds_nothing() {
        assert_eq!(accumulate_coverage(0.0, 0.0, 1.0), 0.0);
        assert_eq!(accumulate_coverage(0.0, 1.0, 0.0), 0.0);
    }

    #[test]
    fn accumulate_clamps_out_of_range_inputs() {
        assert_eq!(accumulate_coverage(0.0, 5.0, 1.0), 1.0);
        assert_eq!(accumulate_coverage(0.0, -1.0, 1.0), 0.0);
    }

    #[test]
    fn overlapping_dabs_do_not_exceed_stroke_opacity() {
        let mut canvas = white_canvas(16);
        let mut wash = WashStroke::default();
        let mask = vec![255u8; 4 * 4];
        for _ in 0..10 {
            wash.blit_dab(&mut canvas, &mask, 4, 4, 4, 4, BLACK, 1.0, 0.5, ColorBlendMode::Normal, false);
        }
        // Cap 0.5 black over white is 127 or 128 per channel, however many dabs land.
        let value = pixel(&canvas, 5, 5)[0];
        assert!((126..=129).contains(&value), "wash cap should give about 128, got {value}");
    }

    #[test]
    fn flow_accumulates_within_the_cap() {
        let mut canvas = white_canvas(16);
        let mut wash = WashStroke::default();
        let mask = vec![255u8; 1];
        wash.blit_dab(&mut canvas, &mask, 1, 1, 3, 3, BLACK, 0.25, 1.0, ColorBlendMode::Normal, false);
        let first = pixel(&canvas, 3, 3)[0];
        wash.blit_dab(&mut canvas, &mask, 1, 1, 3, 3, BLACK, 0.25, 1.0, ColorBlendMode::Normal, false);
        let second = pixel(&canvas, 3, 3)[0];
        assert!(second < first, "a second dab should darken more: {first} then {second}");
    }

    #[test]
    fn zero_flow_or_zero_mask_paints_nothing() {
        let mut canvas = white_canvas(8);
        let mut wash = WashStroke::default();
        wash.blit_dab(&mut canvas, &[255], 1, 1, 2, 2, BLACK, 0.0, 1.0, ColorBlendMode::Normal, false);
        wash.blit_dab(&mut canvas, &[0], 1, 1, 2, 2, BLACK, 1.0, 1.0, ColorBlendMode::Normal, false);
        assert_eq!(pixel(&canvas, 2, 2), [255, 255, 255, 255]);
    }

    #[test]
    fn dab_off_the_canvas_returns_none_and_negative_positions_clip() {
        let mut canvas = white_canvas(8);
        let mut wash = WashStroke::default();
        assert!(wash.blit_dab(&mut canvas, &[255; 4], 2, 2, 20, 20, BLACK, 1.0, 1.0, ColorBlendMode::Normal, false).is_none());
        let rect = wash.blit_dab(&mut canvas, &[255; 4], 2, 2, -1, -1, BLACK, 1.0, 1.0, ColorBlendMode::Normal, false).unwrap();
        assert_eq!(rect, Rect::new(0, 0, 1, 1));
        assert_eq!(pixel(&canvas, 0, 0)[0], 0);
    }

    #[test]
    fn buffers_grow_without_losing_earlier_stroke_pixels() {
        let mut canvas = white_canvas(64);
        let mut wash = WashStroke::default();
        let mask = vec![255u8; 4];
        wash.blit_dab(&mut canvas, &mask, 2, 2, 2, 2, BLACK, 1.0, 1.0, ColorBlendMode::Normal, false);
        wash.blit_dab(&mut canvas, &mask, 2, 2, 50, 50, BLACK, 1.0, 1.0, ColorBlendMode::Normal, false);
        assert_eq!(pixel(&canvas, 2, 2)[0], 0, "first dab survives the buffer growth");
        assert_eq!(pixel(&canvas, 50, 50)[0], 0);
        assert_eq!(pixel(&canvas, 20, 20), [255, 255, 255, 255], "untouched pixels keep the original");
    }

    #[test]
    fn erase_removes_alpha_under_the_cap() {
        let mut canvas = CanvasView::with_color(8, 8, [10, 20, 30, 255]);
        let mut wash = WashStroke::default();
        wash.blit_dab(&mut canvas, &[255], 1, 1, 4, 4, [0, 0, 0, 255], 1.0, 0.5, ColorBlendMode::Erase, false);
        let alpha = pixel(&canvas, 4, 4)[3];
        assert!((126..=129).contains(&alpha), "erase at a 0.5 cap should leave about half alpha, got {alpha}");
    }

    #[test]
    fn alpha_lock_keeps_alpha_and_skips_transparent_pixels() {
        let mut canvas = CanvasView::with_color(8, 8, [0, 0, 0, 0]);
        canvas.buffer[(2 * 8 + 2) * 4 + 3] = 200;
        let mut wash = WashStroke::default();
        wash.blit_dab(&mut canvas, &[255; 4], 2, 2, 2, 2, [255, 0, 0, 255], 1.0, 1.0, ColorBlendMode::Normal, true);
        assert_eq!(pixel(&canvas, 2, 2)[3], 200, "locked alpha stays");
        assert_eq!(pixel(&canvas, 3, 3), [0, 0, 0, 0], "transparent pixels stay transparent");
    }

    /// A straight engine stroke with overlapping dabs, painted in the given mode. Returns the centre pixel's red.
    fn engine_stroke_centre_red(painting_mode: crate::brush::PaintingMode, opacity: f32) -> u8 {
        use crate::brush::config::BrushConfig;
        use crate::brush::engine::PixelBrushEngine;
        use crate::stroke::StrokeEvent;
        let config = BrushConfig {
            diameter: 12.0,
            spacing: 0.1,
            softness: 0.0,
            antialias: false,
            size_by_pressure: false,
            color: BLACK,
            opacity,
            flow: 1.0,
            painting_mode,
            ..BrushConfig::default()
        };
        let mut engine = PixelBrushEngine::new(config);
        let mut canvas = white_canvas(64);
        engine.begin_stroke(StrokeEvent::new(10.0, 32.0, 1.0, 0.0), &mut canvas);
        for step in 1..=30 {
            engine.paint_to(StrokeEvent::new(10.0 + step as f32, 32.0, 1.0, step as f32 * 0.01), &mut canvas);
        }
        engine.finish_stroke(&mut canvas);
        pixel(&canvas, 25, 32)[0]
    }

    #[test]
    fn wash_stroke_is_capped_at_stroke_opacity_and_buildup_is_not() {
        use crate::brush::PaintingMode;
        let wash = engine_stroke_centre_red(PaintingMode::Wash, 0.5);
        let buildup = engine_stroke_centre_red(PaintingMode::Buildup, 0.5);
        assert!((120..=136).contains(&wash), "wash should sit at the 0.5 cap, got {wash}");
        assert!(buildup < 60, "buildup overlapping dabs should darken past the cap, got {buildup}");
    }

    #[test]
    fn wash_stroke_at_full_opacity_is_solid_black() {
        use crate::brush::PaintingMode;
        assert_eq!(engine_stroke_centre_red(PaintingMode::Wash, 1.0), 0);
    }
}
