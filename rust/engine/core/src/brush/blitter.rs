use crate::brush::pixel_surface::PixelSurface;
use crate::brush::rect::Rect;
use crate::brush::ColorBlendMode;

/// Settings shared by every pixel of one dab.
struct DabPaint {
    color: [u8; 4],
    flow_alpha_scale: f32,
    /// `flow_alpha_scale` in 1/256 units, for the integer Normal fast path.
    flow_scale_256: u32,
    blend_mode: ColorBlendMode,
    alpha_locked: bool,
}

/// New RGBA for one destination pixel under one dab, or `None` when the dab leaves it unchanged.
/// Normal mode uses integer math; other modes go through `composite_pixel`.
#[inline]
fn dab_pixel_out(dst: [u8; 4], dab_alpha: u8, paint: &DabPaint) -> Option<[u8; 4]> {
    if dab_alpha == 0 {
        return None;
    }
    let sa = ((dab_alpha as u32 * paint.flow_scale_256) >> 8).min(255);
    let is_normal_mode = paint.blend_mode == ColorBlendMode::Normal;
    if paint.alpha_locked {
        // Alpha Lock: never paint transparent pixels, and keep the destination alpha.
        if dst[3] == 0 || sa == 0 {
            return None;
        }
        let rgb = if is_normal_mode {
            normal_locked_rgb(dst, paint.color, sa)
        } else {
            let src_pixel = [paint.color[0], paint.color[1], paint.color[2], dab_alpha];
            let out = crate::brush::composite_pixel(dst, src_pixel, paint.flow_alpha_scale, paint.blend_mode);
            [out[0], out[1], out[2]]
        };
        return Some([rgb[0], rgb[1], rgb[2], dst[3]]);
    }
    if is_normal_mode {
        return if sa == 0 { None } else { Some(normal_over(dst, paint.color, sa)) };
    }
    let src_pixel = [paint.color[0], paint.color[1], paint.color[2], dab_alpha];
    Some(crate::brush::composite_pixel(dst, src_pixel, paint.flow_alpha_scale, paint.blend_mode))
}

/// Alpha-locked Normal: RGB moves toward the brush color by `sa` (0..255), rounded.
#[inline]
fn normal_locked_rgb(dst: [u8; 4], color: [u8; 4], sa: u32) -> [u8; 3] {
    let inv_sa = 255 - sa;
    let mut rgb = [0u8; 3];
    for channel in 0..3 {
        rgb[channel] = ((color[channel] as u32 * sa + dst[channel] as u32 * inv_sa + 127) / 255).min(255) as u8;
    }
    rgb
}

/// Porter-Duff Over of the brush color at alpha `sa` (0..255) onto `dst`, in integers.
#[inline]
fn normal_over(dst: [u8; 4], color: [u8; 4], sa: u32) -> [u8; 4] {
    let da = dst[3] as u32;
    if da == 0 {
        return [color[0], color[1], color[2], sa as u8];
    }
    if sa == 255 {
        return [color[0], color[1], color[2], 255];
    }
    let inv_sa = 255 - sa;
    let out_a = sa + (da * inv_sa + 127) / 255;
    let factor_dst = (da * inv_sa + 127) / 255;
    let mut out = [0u8; 4];
    for channel in 0..3 {
        out[channel] = ((color[channel] as u32 * sa + dst[channel] as u32 * factor_dst) / out_a).min(255) as u8;
    }
    out[3] = out_a.min(255) as u8;
    out
}

/// Performs Porter-Duff Over alpha compositing in-place into canvas memory.
#[derive(Debug, Default, Clone, Copy)]
pub struct CanvasBlitter;

impl CanvasBlitter {
    /// Constructs a new `CanvasBlitter`.
    pub fn new() -> Self {
        Self
    }

    /// Composites a single grayscale dab alpha mask onto the target RGBA canvas buffer,
    /// with optional alpha locking to preserve transparent pixels and destination alpha.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_dab_locked(
        &self,
        canvas: &mut impl PixelSurface,
        dab_mask: &[u8],
        dab_w: usize,
        dab_h: usize,
        dest_x: i32,
        dest_y: i32,
        color: [u8; 4],
        flow_opacity: f32,
        blend_mode: ColorBlendMode,
        alpha_locked: bool,
    ) -> Option<Rect> {
        let x_start = dest_x.max(0);
        let y_start = dest_y.max(0);
        let x_end = (dest_x + dab_w as i32).min(canvas.surface_width() as i32);
        let y_end = (dest_y + dab_h as i32).min(canvas.surface_height() as i32);

        if x_start >= x_end || y_start >= y_end {
            return None;
        }

        let ba = color[3];
        let flow_alpha_scale = if blend_mode == ColorBlendMode::Erase {
            flow_opacity
        } else {
            (ba as f32 / 255.0) * flow_opacity
        };

        let flow_scale_256 = (flow_alpha_scale * 256.0).round().clamp(0.0, 256.0) as u32;

        let paint = DabPaint {
            color,
            flow_alpha_scale,
            flow_scale_256,
            blend_mode,
            alpha_locked,
        };

        for y in y_start..y_end {
            let dab_row = ((y - dest_y) as usize) * dab_w;

            for x in x_start..x_end {
                let dab_col = (x - dest_x) as usize;
                let dab_alpha = dab_mask[dab_row + dab_col];
                if dab_alpha == 0 {
                    continue;
                }
                let dst = canvas.read_pixel(x as u32, y as u32);
                if let Some(out) = dab_pixel_out(dst, dab_alpha, &paint) {
                    canvas.write_pixel(x as u32, y as u32, out);
                }
            }
        }

        Some(Rect::new(
            x_start,
            y_start,
            x_end - x_start,
            y_end - y_start,
        ))
    }

    /// Composites a single grayscale dab alpha mask onto the target RGBA canvas buffer.
    ///
    /// # Arguments
    /// * `canvas` - Target mutable canvas buffer.
    /// * `dab_mask` - Flat array of alpha values `[0..255]`.
    /// * `dab_w` - Width of the dab mask.
    /// * `dab_h` - Height of the dab mask.
    /// * `dest_x` - Canvas X position where the dab top-left begins.
    /// * `dest_y` - Canvas Y position where the dab top-left begins.
    /// * `color` - Brush RGBA8 color.
    /// * `flow_opacity` - Combined flow and opacity multiplier in `[0.0..1.0]`.
    ///
    /// Returns the clipped bounding `Rect` modified by this dab, or `None` if completely out of bounds.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_dab(
        &self,
        canvas: &mut impl PixelSurface,
        dab_mask: &[u8],
        dab_w: usize,
        dab_h: usize,
        dest_x: i32,
        dest_y: i32,
        color: [u8; 4],
        flow_opacity: f32,
        blend_mode: ColorBlendMode,
    ) -> Option<Rect> {
        self.blit_dab_locked(
            canvas,
            dab_mask,
            dab_w,
            dab_h,
            dest_x,
            dest_y,
            color,
            flow_opacity,
            blend_mode,
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::canvas::CanvasView;

    #[test]
    fn test_blitter_opaque_over_white() {
        let mut canvas = CanvasView::new(10, 10);
        let blitter = CanvasBlitter::new();

        let mask = vec![255u8; 4]; // 2x2 fully opaque dab
        let rect = blitter.blit_dab(
            &mut canvas,
            &mask,
            2,
            2,
            4,
            4,
            [255, 0, 0, 255], // Red
            1.0,
            crate::brush::ColorBlendMode::Normal,
        );

        assert_eq!(rect, Some(Rect::new(4, 4, 2, 2)));
        assert_eq!(canvas.get_pixel(4, 4), Some([255, 0, 0, 255]));
        assert_eq!(canvas.get_pixel(5, 5), Some([255, 0, 0, 255]));
        // Untouched neighbor should still be white
        assert_eq!(canvas.get_pixel(3, 3), Some([255, 255, 255, 255]));

        // Test erase mode over the red pixels
        let erase_rect = blitter.blit_dab(
            &mut canvas,
            &mask,
            2,
            2,
            4,
            4,
            [0, 0, 0, 0],
            1.0,
            ColorBlendMode::Erase,
        );
        assert_eq!(erase_rect, Some(Rect::new(4, 4, 2, 2)));
        assert_eq!(canvas.get_pixel(4, 4), Some([0, 0, 0, 0]));
    }

    #[test]
    fn test_blitter_alpha_lock_preserves_transparency_and_alpha() {
        let mut canvas = CanvasView::with_color(10, 10, [0, 0, 0, 0]);
        let blitter = CanvasBlitter::new();

        // 1. Paint a semi-transparent blue pixel at (4, 4) with alpha = 120
        canvas.set_pixel(4, 4, [0, 0, 255, 120]);

        // 2. Blit a 2x2 fully opaque red dab at (4, 4) with alpha_locked = true
        let mask = vec![255u8; 4];
        let rect = blitter.blit_dab_locked(
            &mut canvas,
            &mask,
            2,
            2,
            4,
            4,
            [255, 0, 0, 255], // Red
            1.0,
            crate::brush::ColorBlendMode::Normal,
            true, // alpha_locked!
        );

        assert_eq!(rect, Some(Rect::new(4, 4, 2, 2)));

        // Transparent pixels at (5, 4), (4, 5), (5, 5) must NOT be painted!
        assert_eq!(canvas.get_pixel(5, 4), Some([0, 0, 0, 0]));
        assert_eq!(canvas.get_pixel(4, 5), Some([0, 0, 0, 0]));
        assert_eq!(canvas.get_pixel(5, 5), Some([0, 0, 0, 0]));

        // Pixel at (4, 4) should have turned red, but with its original alpha of 120 preserved!
        let p = canvas.get_pixel(4, 4).unwrap();
        assert_eq!(p[0], 255); // Red
        assert_eq!(p[1], 0);   // Green
        assert_eq!(p[2], 0);   // Blue
        assert_eq!(p[3], 120); // Alpha strictly preserved!
    }
}
