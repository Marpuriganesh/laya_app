use std::sync::Arc;

use super::krita_mask::{AutoMask, AutoMaskShape};

/// Represents the type and geometry configuration of a brush tip.
#[derive(Debug, Clone, PartialEq)]
pub enum BrushTipType {
    /// Procedurally generated elliptical/circular auto-brush tip.
    Auto {
        /// Aspect ratio of vertical to horizontal radius in `[0.01..1.0]`. 1.0 = round circle.
        aspect_ratio: f32,
        /// Rotation angle of the brush tip in radians.
        angle_radians: f32,
    },
    /// Predefined raster image stamp (e.g. loaded from `.gbr` or image).
    Predefined {
        tip_data: Arc<PredefinedTipData>,
        /// Scale multiplier applied on top of dynamic brush sizing.
        scale: f32,
        /// Rotation angle of the stamp in radians.
        angle_radians: f32,
    },
}

impl BrushTipType {
    /// Half the dab box in pixels, `(half_width, half_height)`, for a dab of `diameter` at full size.
    /// Auto tips are a square box of `diameter`. Image tips are `diameter * scale` wide and
    /// `diameter * scale * h / w` tall, so the image centre sits on the stroke point on both axes.
    pub fn half_extent(&self, diameter: f32) -> (f32, f32) {
        match self {
            Self::Auto { .. } => (diameter * 0.5, diameter * 0.5),
            Self::Predefined { tip_data, scale, .. } => {
                let half_width = diameter * scale * 0.5;
                let height_ratio = tip_data.height as f32 / tip_data.width.max(1) as f32;
                (half_width, half_width * height_ratio)
            }
        }
    }
}

impl Default for BrushTipType {
    fn default() -> Self {
        Self::Auto {
            aspect_ratio: 1.0,
            angle_radians: 0.0,
        }
    }
}

/// Raw backing buffer for a predefined image tip (.gbr or PNG).
#[derive(Debug, Clone, PartialEq)]
pub struct PredefinedTipData {
    pub width: u32,
    pub height: u32,
    /// Grayscale alpha mask in `[0..255]`.
    /// White is color (255 = fully opaque ink), Black is transparent (0 = transparent).
    pub mask: Vec<u8>,
    /// Optional RGBA data if this is a full-color brush stamp.
    pub color_data: Option<Vec<u8>>,
}

impl PredefinedTipData {
    /// Creates a new grayscale predefined tip from raw bytes.
    /// By default, White is color (255 = fully opaque ink), Black is transparent (0 = transparent).
    /// If `invert` is true, values are inverted (`alpha = 255 - raw_byte`).
    pub fn from_gbr_grayscale(width: u32, height: u32, raw_bytes: &[u8], invert: bool) -> Self {
        let mask = if invert {
            raw_bytes.iter().map(|&b| 255 - b).collect()
        } else {
            raw_bytes.to_vec()
        };
        Self {
            width,
            height,
            mask,
            color_data: None,
        }
    }

    /// Creates a predefined tip from RGBA8 interleaved pixels.
    ///
    /// # Opacity & Transparency Resolution (matching Krita KisCustomImageBrush):
    /// 1. If the image has an alpha channel with real transparency (any alpha < 255),
    ///    the alpha channel is used directly (alpha 255 = opaque ink, 0 = transparent).
    /// 2. If the image is fully opaque (all alpha == 255, e.g. standard PNG brush drawn on paper):
    ///    - If corners are bright/white (average corner luminance > 128), it represents black/dark
    ///      ink drawn on white paper (like Krita's chalk.png and bristles_*.png).
    ///      The luminance is inverted (`alpha = 255 - lum`), turning the white paper transparent (0)
    ///      and dark ink marks opaque (up to 255).
    ///    - If corners are dark (average corner luminance <= 128), it represents light/white marks
    ///      on a dark background (`alpha = lum`), turning the dark background transparent (0).
    pub fn from_rgba(width: u32, height: u32, rgba_bytes: &[u8]) -> Self {
        let pixel_count = (width * height) as usize;
        let mut mask = Vec::with_capacity(pixel_count);
        let mut has_transparency = false;

        for chunk in rgba_bytes.chunks_exact(4) {
            if chunk[3] < 255 {
                has_transparency = true;
            }
            mask.push(chunk[3]);
        }

        if !has_transparency && pixel_count > 0 {
            let w = width as usize;
            let h = height as usize;
            let sample_lum = |x: usize, y: usize| -> f32 {
                let idx = (y * w + x) * 4;
                0.299 * rgba_bytes[idx] as f32
                    + 0.587 * rgba_bytes[idx + 1] as f32
                    + 0.114 * rgba_bytes[idx + 2] as f32
            };

            let c_tl = sample_lum(0, 0);
            let c_tr = sample_lum(w.saturating_sub(1), 0);
            let c_bl = sample_lum(0, h.saturating_sub(1));
            let c_br = sample_lum(w.saturating_sub(1), h.saturating_sub(1));
            let avg_corner_lum = (c_tl + c_tr + c_bl + c_br) * 0.25;

            // If corners are white/bright (> 128), this is ink on white paper -> invert paper to transparent
            let invert_paper = avg_corner_lum > 128.0;

            mask.clear();
            for chunk in rgba_bytes.chunks_exact(4) {
                let lum = (0.299 * chunk[0] as f32 + 0.587 * chunk[1] as f32 + 0.114 * chunk[2] as f32).round() as u8;
                let alpha = if invert_paper { 255 - lum } else { lum };
                mask.push(alpha);
            }
        }

        Self {
            width,
            height,
            mask,
            color_data: Some(rgba_bytes.to_vec()),
        }
    }
}

/// Renders dab alpha masks for Auto (analytical circle/ellipse) and Predefined tips.
#[derive(Debug, Default, Clone, Copy)]
pub struct BrushTipRasterizer;

impl BrushTipRasterizer {
    pub fn new() -> Self {
        Self
    }

    /// Renders an AutoBrush circular or elliptical tip matching Krita's `KisCircleMaskGenerator`
    /// (or `KisGaussCircleMaskGenerator` when `mask_shape` is `Gauss`).
    ///
    /// The falloff, anti-aliasing and supersampling live in `krita_mask::AutoMask`.
    /// Coordinates are rotated into brush space there as
    ///   x_r = dx * cos(θ) + dy * sin(θ)
    ///   y_r = -dx * sin(θ) + dy * cos(θ)
    #[allow(clippy::too_many_arguments)]
    pub fn render_auto_brush(
        &self,
        radius: f32,
        aspect_ratio: f32,
        angle_rad: f32,
        softness: f32,
        sub_x: f32,
        sub_y: f32,
        antialias: bool,
        mask_shape: AutoMaskShape,
        out_mask: &mut Vec<u8>,
    ) -> (usize, usize) {
        let size = (radius * 2.0).ceil() as usize + 2;
        let total_pixels = size * size;
        if out_mask.len() < total_pixels {
            out_mask.resize(total_pixels, 0);
        }

        let mask = AutoMask::new(mask_shape, radius, aspect_ratio, angle_rad, softness, antialias);

        for y in 0..size {
            let dy = (y as f32 + 0.5) - sub_y;
            let row = y * size;
            for x in 0..size {
                let dx = (x as f32 + 0.5) - sub_x;
                out_mask[row + x] = mask.alpha_at_pixel(dx, dy);
            }
        }

        (size, size)
    }

    /// Renders a Predefined Brush Tip (stamped image mask) scaled and rotated via bilinear interpolation.
    ///
    /// Each sample's source position is closed-form: a row origin plus `x * step`, with the step in source pixels per
    /// mask pixel. The GPU evaluates the same expressions in the same order (`shaders/dab.wgsl`, `image_alpha`), so both
    /// sides agree on every sample. A sample is cut when it lies outside the source by more than `IMAGE_TIP_CUT_EPS`.
    pub fn render_predefined_tip(
        &self,
        tip: &PredefinedTipData,
        target_diameter: f32,
        angle_rad: f32,
        sub_x: f32,
        sub_y: f32,
        out_mask: &mut Vec<u8>,
    ) -> (usize, usize) {
        let src_w = tip.width as f32;
        let src_h = tip.height as f32;
        // Krita sizes an image tip by its width: width = size, height = size * h / w.
        // Uniform scale, so a tall tip is not squeezed into a square (KisPredefinedBrushModel, scale = size / width).
        let scale = target_diameter / src_w.max(1.0);
        let size_x = target_diameter.ceil() as usize + 2;
        let size_y = (src_h * scale).ceil() as usize + 2;
        let total_pixels = size_x * size_y;
        if out_mask.len() < total_pixels {
            out_mask.resize(total_pixels, 0);
        }

        let inv_scale = 1.0 / scale.max(0.001);
        let src_cx = src_w * 0.5;
        let src_cy = src_h * 0.5;
        let start_dx = 0.5 - sub_x;
        let mask = TipMaskView { data: &tip.mask, width: tip.width as usize, height: tip.height as usize };
        // A 1 px side has no inside sample (see `image_tip_weight`), so the whole mask is empty.
        if tip.width <= 1 || tip.height <= 1 {
            out_mask[..total_pixels].fill(0);
            return (size_x, size_y);
        }

        // Fast path for non-rotated brush tips (common 95% case). The same expressions as the rotated path at
        // cos = 1, sin = 0, so the GPU can use that path for these dabs too.
        if angle_rad.abs() < 0.0001 {
            // Columns do not depend on the row: their source x and x fade are computed once.
            let x_origin = start_dx * inv_scale + src_cx;
            let columns: Vec<(f32, f32)> = (0..size_x)
                .map(|x| {
                    let xr = x_origin + x as f32 * inv_scale;
                    (xr, image_tip_weight(xr, src_w))
                })
                .collect();
            for y in 0..size_y {
                let dy = (y as f32 + 0.5) - sub_y;
                let yr = dy * inv_scale + src_cy;
                let row = y * size_x;
                let weight_y = image_tip_weight(yr, src_h);
                if weight_y <= 0.0 {
                    out_mask[row..row + size_x].fill(0);
                    continue;
                }
                for (x, &(xr, weight_x)) in columns.iter().enumerate() {
                    let weight = weight_x * weight_y;
                    out_mask[row + x] = if weight > 0.0 { mask.sample(xr, yr, weight) } else { 0 };
                }
            }
        } else {
            // General rotated path. The box stays axis-aligned: the tip is sampled inside it, so its corners are cut.
            let cos_a = (-angle_rad).cos();
            let sin_a = (-angle_rad).sin();
            let step_xr = cos_a * inv_scale;
            let step_yr = sin_a * inv_scale;
            // The range where both fades are exactly 1 (see `edge_weight`).
            let interior_x_hi = (IMAGE_TIP_CUT_EPS, src_w - 1.0 - IMAGE_TIP_CUT_EPS);
            let interior_y_hi = (IMAGE_TIP_CUT_EPS, src_h - 1.0 - IMAGE_TIP_CUT_EPS);

            for y in 0..size_y {
                let dy = (y as f32 + 0.5) - sub_y;
                let row = y * size_x;
                // Row origin: the source point of the mask pixel at x = 0.
                let row_xr = (start_dx * cos_a - dy * sin_a) * inv_scale + src_cx;
                let row_yr = (start_dx * sin_a + dy * cos_a) * inv_scale + src_cy;

                for x in 0..size_x {
                    let xr = row_xr + x as f32 * step_xr;
                    let yr = row_yr + x as f32 * step_yr;
                    out_mask[row + x] = if interior_x_hi.0 <= xr && xr <= interior_x_hi.1 && interior_y_hi.0 <= yr && yr <= interior_y_hi.1 {
                        mask.sample(xr, yr, 1.0)
                    } else {
                        let weight = edge_weight(xr, src_w) * edge_weight(yr, src_h);
                        if weight > 0.0 { mask.sample(xr, yr, weight) } else { 0 }
                    };
                }
            }
        }

        (size_x, size_y)
    }
}

/// Width, in source pixels, of the band at each edge where the tip fades out. Samples at the edge itself (0 and
/// `src - 1`) keep the full rule: full weight at 0, none at `src - 1`. A power of two, so it is exact in float.
pub const IMAGE_TIP_CUT_EPS: f32 = 1.0 / 1024.0;

/// Weight of one sample coordinate in `[0, 1]`: 1 in the interior, falling linearly to 0 across `IMAGE_TIP_CUT_EPS`
/// below 0 and below `src - 1`. A fade, not a step, so a float difference of the CPU and GPU moves a pixel by a
/// fraction of a level. A 1 px side (`src <= 1`) has no inside sample: weight 0, so the dab is empty.
pub fn image_tip_weight(coord: f32, src_len: f32) -> f32 {
    if src_len <= 1.0 {
        return 0.0;
    }
    let from_low_edge = (coord + IMAGE_TIP_CUT_EPS) * (1.0 / IMAGE_TIP_CUT_EPS);
    let from_high_edge = (src_len - 1.0 - coord) * (1.0 / IMAGE_TIP_CUT_EPS);
    from_low_edge.min(from_high_edge).clamp(0.0, 1.0)
}

/// `image_tip_weight` with the interior skipped: away from both edges the weight is exactly 1, so the fade arithmetic
/// runs only in the band. Same values as `image_tip_weight` everywhere.
#[inline(always)]
fn edge_weight(coord: f32, src_len: f32) -> f32 {
    if coord >= IMAGE_TIP_CUT_EPS && coord <= src_len - 1.0 - IMAGE_TIP_CUT_EPS {
        1.0
    } else if coord < -IMAGE_TIP_CUT_EPS || coord > src_len - 1.0 {
        // Beyond the fade band on either side: the fade is 0 there, so no arithmetic is needed.
        0.0
    } else {
        image_tip_weight(coord, src_len)
    }
}

/// Read-only view of a predefined tip's alpha bytes, for bilinear sampling.
struct TipMaskView<'a> {
    data: &'a [u8],
    width: usize,
    height: usize,
}

impl TipMaskView<'_> {
    /// Bilinear sample at source point (xr, yr), scaled by `weight` (the product of the two edge fades, above 0) and
    /// rounded as `(sample * weight + 0.5) as u8`. Coordinates just below zero are read at zero.
    #[inline(always)]
    fn sample(&self, xr: f32, yr: f32, weight: f32) -> u8 {
        let xr = xr.max(0.0);
        let yr = yr.max(0.0);
        let x0 = xr.floor() as usize;
        let y0 = yr.floor() as usize;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let fx = xr - x0 as f32;
        let fy = yr - y0 as f32;
        let row0 = y0 * self.width;
        let row1 = y1 * self.width;
        let p00 = self.data[row0 + x0] as f32;
        let p10 = self.data[row0 + x1] as f32;
        let p01 = self.data[row1 + x0] as f32;
        let p11 = self.data[row1 + x1] as f32;
        let top = p00 + (p10 - p00) * fx;
        let bottom = p01 + (p11 - p01) * fx;
        let sample = top * (1.0 - fy) + bottom * fy;
        (sample * weight + 0.5) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_auto_brush_circle() {
        let rasterizer = BrushTipRasterizer::new();
        let mut mask = Vec::new();
        let (w, h) = rasterizer.render_auto_brush(10.0, 1.0, 0.0, 0.5, 10.0, 10.0, true, Default::default(), &mut mask);
        assert_eq!(w, h);
        // Center pixel must be opaque
        let center = 10 * w + 10;
        assert_eq!(mask[center], 255);
    }

    /// Alpha-weighted centre of a rendered mask, in mask pixel coordinates (pixel `x` has its centre at `x + 0.5`).
    fn mask_centroid(mask: &[u8], width: usize) -> (f32, f32) {
        let (mut weight, mut sum_x, mut sum_y) = (0.0_f32, 0.0_f32, 0.0_f32);
        for (index, &alpha) in mask.iter().enumerate() {
            let (x, y) = ((index % width) as f32 + 0.5, (index / width) as f32 + 0.5);
            weight += alpha as f32;
            sum_x += alpha as f32 * x;
            sum_y += alpha as f32 * y;
        }
        (sum_x / weight, sum_y / weight)
    }

    #[test]
    fn test_subpixel_dab_is_centred_on_the_event_without_antialias() {
        // Krita splits the coordinate into a whole pixel plus a fraction and puts the ellipse centre on the event.
        let rasterizer = BrushTipRasterizer::new();
        let mut mask = Vec::new();
        // Radius 6 so the discrete disc's centroid is accurate to well under 0.05 px.
        let (w, _) = rasterizer.render_auto_brush(6.0, 1.0, 0.0, 0.5, 6.3, 7.6, false, Default::default(), &mut mask);
        let (cx, cy) = mask_centroid(&mask, w);
        assert!((cx - 6.3).abs() < 0.05, "centroid x {cx}");
        assert!((cy - 7.6).abs() < 0.05, "centroid y {cy}");
    }

    #[test]
    fn test_antialiased_small_dab_keeps_krita_sample_offset() {
        // Radius 2 with AA uses a 3x3 grid at offsets s/3 (Krita scalar applicator), so the
        // coverage centre sits 1/3 px up-left of the event. This pins that Krita quirk.
        let rasterizer = BrushTipRasterizer::new();
        let mut mask = Vec::new();
        let (w, _) = rasterizer.render_auto_brush(2.0, 1.0, 0.0, 0.5, 3.3, 4.6, true, Default::default(), &mut mask);
        let (cx, cy) = mask_centroid(&mask, w);
        assert!((cx - (3.3 - 1.0 / 3.0)).abs() < 0.05, "centroid x {cx}");
        assert!((cy - (4.6 - 1.0 / 3.0)).abs() < 0.05, "centroid y {cy}");
    }

    #[test]
    fn test_gauss_tip_renders_a_different_mask_than_circle() {
        let rasterizer = BrushTipRasterizer::new();
        let (mut circle, mut gauss) = (Vec::new(), Vec::new());
        rasterizer.render_auto_brush(8.0, 1.0, 0.0, 0.5, 9.0, 9.0, true, AutoMaskShape::Circle, &mut circle);
        rasterizer.render_auto_brush(8.0, 1.0, 0.0, 0.5, 9.0, 9.0, true, AutoMaskShape::Gauss, &mut gauss);
        assert_ne!(circle, gauss);
        // Gauss is an erf profile: the centre is opaque (254 or 255, since Krita truncates the float alpha).
        let centre = 9 * 18 + 9;
        assert!(gauss[centre] >= 254, "centre alpha {}", gauss[centre]);
        assert_eq!(gauss[0], 0);
    }

    #[test]
    fn test_render_auto_brush_ellipse() {
        let rasterizer = BrushTipRasterizer::new();
        let mut mask = Vec::new();
        // Aspect ratio 0.5 (half height)
        let (w, h) = rasterizer.render_auto_brush(10.0, 0.5, 0.0, 0.0, 10.0, 10.0, true, Default::default(), &mut mask);
        assert_eq!(w, h);
        assert_eq!(mask[10 * w + 10], 255);
    }

    #[test]
    fn test_predefined_gbr_opacity_mapping() {
        // Direct opacity: byte 255 (white ink) is 255 opaque, 0 (black background) is 0 transparent
        let tip = PredefinedTipData::from_gbr_grayscale(2, 2, &[0, 255, 128, 0], false);
        assert_eq!(tip.mask[0], 0);
        assert_eq!(tip.mask[1], 255);
        assert_eq!(tip.mask[2], 128);
        assert_eq!(tip.mask[3], 0);

        // Invert option: when invert is true, 0 becomes 255 and 255 becomes 0
        let tip_inv = PredefinedTipData::from_gbr_grayscale(2, 2, &[0, 255, 128, 0], true);
        assert_eq!(tip_inv.mask[0], 255);
        assert_eq!(tip_inv.mask[1], 0);
        assert_eq!(tip_inv.mask[2], 127);
        assert_eq!(tip_inv.mask[3], 255);
    }

    #[test]
    fn test_predefined_rgba_white_paper_png() {
        // Simulating a 2x2 PNG drawn with black ink on white paper:
        // Corners: white paper [255, 255, 255, 255]
        // Center/Ink: dark bristle [0, 0, 0, 255]
        let pixels = [
            255, 255, 255, 255, // White paper (corner)
            0,   0,   0,   255, // Black ink
            255, 255, 255, 255, // White paper
            255, 255, 255, 255, // White paper
        ];
        let tip = PredefinedTipData::from_rgba(2, 2, &pixels);
        // White paper should be 0 (transparent background), black ink should be 255 (opaque ink)
        assert_eq!(tip.mask[0], 0);
        assert_eq!(tip.mask[1], 255);
        assert_eq!(tip.mask[2], 0);
        assert_eq!(tip.mask[3], 0);
    }

    #[test]
    fn test_predefined_rgba_transparent_png() {
        // Simulating a 2x2 PNG with actual transparency channel:
        let pixels = [
            0,   0,   0,   0,   // Transparent background
            255, 0,   0,   255, // Opaque dab
            0,   0,   0,   0,   // Transparent
            255, 0,   0,   128, // 50% alpha
        ];
        let tip = PredefinedTipData::from_rgba(2, 2, &pixels);
        assert_eq!(tip.mask[0], 0);
        assert_eq!(tip.mask[1], 255);
        assert_eq!(tip.mask[2], 0);
        assert_eq!(tip.mask[3], 128);
    }
}

#[cfg(test)]
mod image_tip_edge_tests {
    use super::*;

    #[test]
    fn weight_is_one_inside_and_zero_beyond_the_fade_band() {
        let src = 20.0;
        assert_eq!(image_tip_weight(0.0, src), 1.0, "the first source pixel centre edge keeps full weight");
        assert_eq!(image_tip_weight(src - 1.0 - IMAGE_TIP_CUT_EPS, src), 1.0, "the interior ends at the fade band");
        assert_eq!(image_tip_weight(-IMAGE_TIP_CUT_EPS, src), 0.0, "below the band is cut");
        assert_eq!(image_tip_weight(src - 1.0, src), 0.0, "the last row or column is cut");
        assert_eq!(image_tip_weight(-5.0, src), 0.0, "negative out of range");
        assert_eq!(image_tip_weight(src + 3.0, src), 0.0, "past the far edge");
    }

    #[test]
    fn weight_fades_linearly_inside_the_band() {
        let src = 20.0;
        let mid_high = src - 1.0 - IMAGE_TIP_CUT_EPS / 2.0;
        assert!((image_tip_weight(mid_high, src) - 0.5).abs() < 1e-6);
        let mid_low = -IMAGE_TIP_CUT_EPS / 2.0;
        assert!((image_tip_weight(mid_low, src) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_one_pixel_side_has_no_inside_sample_at_any_coordinate() {
        for src in [0.0_f32, 1.0] {
            for coord in [-2.0_f32, -IMAGE_TIP_CUT_EPS, 0.0, 0.5, 1.0, 3.0] {
                assert_eq!(image_tip_weight(coord, src), 0.0, "src {src} coord {coord}");
                assert_eq!(edge_weight(coord, src), 0.0, "edge_weight src {src} coord {coord}");
            }
        }
    }

    #[test]
    fn edge_weight_matches_image_tip_weight_over_the_whole_range() {
        for src in [2.0_f32, 3.5, 40.0, 2048.0] {
            let mut coord = -2.0_f32;
            while coord < src + 1.0 {
                assert_eq!(edge_weight(coord, src), image_tip_weight(coord, src), "src {src} coord {coord}");
                coord += 0.0007;
            }
        }
    }

    #[test]
    fn a_one_ulp_change_at_the_edge_moves_the_weight_by_a_fraction_of_a_level() {
        // The GPU and CPU may differ by one ulp of a coordinate. Near the edge the weight must barely move.
        let src = 2048.0_f32;
        for coord in [0.0_f32, src - 1.0 - 0.5] {
            let next = f32::from_bits(coord.to_bits() + 1);
            let change = (image_tip_weight(next, src) - image_tip_weight(coord, src)).abs();
            assert!(change * 255.0 < 0.5, "coord {coord}: weight moved {change} for one ulp");
        }
    }
}

#[cfg(test)]
mod image_tip_size_tests {
    use super::*;

    /// A solid white mask of the given tip size, so every sampled pixel is inked.
    fn solid_tip(width: u32, height: u32) -> PredefinedTipData {
        PredefinedTipData { width, height, mask: vec![255; (width * height) as usize], color_data: None }
    }

    /// Number of inked pixels along the middle row (x-extent) and middle column (y-extent) of a dab box.
    fn inked_extent(mask: &[u8], box_w: usize, box_h: usize) -> (usize, usize) {
        let row = box_h / 2;
        let col = box_w / 2;
        let width = (0..box_w).filter(|&x| mask[row * box_w + x] > 127).count();
        let height = (0..box_h).filter(|&y| mask[y * box_w + col] > 127).count();
        (width, height)
    }

    #[test]
    fn tall_image_tip_is_as_wide_as_the_size_and_scales_height_by_aspect() {
        // 20 px wide, 40 px tall. Krita: width = size, height = size * 40 / 20 = 2 x size.
        let tip = solid_tip(20, 40);
        let mut mask = Vec::new();
        let (box_w, box_h) = BrushTipRasterizer::new().render_predefined_tip(&tip, 10.0, 0.0, 5.0, 10.0, &mut mask);
        let (width, height) = inked_extent(&mask, box_w, box_h);
        assert!((9..=11).contains(&width), "width {width} should be the size 10");
        assert!((19..=21).contains(&height), "height {height} should be 20");
    }

    #[test]
    fn wide_image_tip_is_as_wide_as_the_size() {
        let tip = solid_tip(40, 20);
        let mut mask = Vec::new();
        let (box_w, box_h) = BrushTipRasterizer::new().render_predefined_tip(&tip, 10.0, 0.0, 5.0, 2.5, &mut mask);
        let (width, height) = inked_extent(&mask, box_w, box_h);
        assert!((9..=11).contains(&width), "width {width} should be the size 10");
        assert!((4..=6).contains(&height), "height {height} should be 5");
    }

    #[test]
    fn half_extent_of_auto_tip_is_a_square_of_the_diameter() {
        let auto = BrushTipType::Auto { aspect_ratio: 0.5, angle_radians: 0.0 };
        assert_eq!(auto.half_extent(10.0), (5.0, 5.0));
    }

    #[test]
    fn half_extent_of_image_tip_follows_width_and_aspect() {
        let predefined = BrushTipType::Predefined { tip_data: Arc::new(solid_tip(20, 40)), scale: 1.0, angle_radians: 0.0 };
        assert_eq!(predefined.half_extent(10.0), (5.0, 10.0));
    }

    #[test]
    fn zero_or_negative_size_image_tip_does_not_panic() {
        let tip = solid_tip(3, 3);
        let mut mask = Vec::new();
        for target in [0.0_f32, -4.0] {
            let (box_w, box_h) = BrushTipRasterizer::new().render_predefined_tip(&tip, target, 0.0, 0.0, 0.0, &mut mask);
            assert!(box_w >= 2 && box_h >= 2);
        }
    }
}
