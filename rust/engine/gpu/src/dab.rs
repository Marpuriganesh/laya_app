//! CPU side of the GPU dab list: turns the core's `DabRecord` log into `GpuDab` instances.
//!
//! The core computes every dab's position, size, angle, flow and texture strength (the dynamics
//! live there). This module only reshapes those values, plus the constants the shader needs
//! (`KritaCircleMask::coefficients`, the texture cut table). Nothing here re-derives dynamics.

use bytemuck::{Pod, Zeroable};
use sketch_core::brush::krita_gauss_mask::{GaussMaskCoefficients, KritaGaussMask};
use sketch_core::brush::krita_mask::{AutoMaskShape, CircleMaskCoefficients, KritaCircleMask};
use sketch_core::brush::texture::{mask_value_for_gray, TextureConfig};
use sketch_core::brush::tip::{BrushTipType, PredefinedTipData};
use sketch_core::brush::{BrushConfig, ColorBlendMode, DabRecord, FuzzyDab};

/// Same floor as `MIN_MASK_DIAMETER_PX` in the core engine: a dab is never narrower than 1 px.
const MIN_MASK_DIAMETER_PX: f32 = 1.0;

/// Bit set in `GpuDab::flags`: the mask has no usable extent and paints nothing.
pub const FLAG_EMPTY: u32 = 1;
/// Bit set in `GpuDab::flags`: anti-aliased falloff (fade pushed out by one pixel).
pub const FLAG_ANTIALIAS: u32 = 2;
/// Bit set in `GpuDab::flags`: the stroke has a paper texture, so the shader applies the cut.
pub const FLAG_TEXTURE: u32 = 4;
/// Bit set in `GpuDab::flags`: gauss (erf) falloff. Clear means the circle falloff.
pub const FLAG_GAUSS: u32 = 8;
/// Bit set in `GpuDab::flags`: image tip (`render_predefined_tip`). The mask is the stroke's uploaded tip texture.
pub const FLAG_IMAGE: u32 = 16;

/// One dab as the shader reads it. Every field is 4 bytes, so the layout matches the WGSL struct `Dab`
/// (116 bytes, no padding). Keep the field order in sync with `shaders/dab.wgsl`.
/// The circle fields are zero for a gauss dab and the gauss fields are zero for a circle dab. The image fields are
/// zero for an auto dab. An image dab reuses `sub_x`, `sub_y`, `cos_a`, `sin_a`, `size_x` and `size_y`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct GpuDab {
    /// Top-left canvas pixel where the mask is composited (after jitter).
    pub blit_x: i32,
    pub blit_y: i32,
    /// Mask box size in pixels. Square for auto tips.
    pub size_x: u32,
    pub size_y: u32,
    /// Sub-pixel dab centre inside the mask box: the mask samples at `(index + 0.5) - sub`.
    pub sub_x: f32,
    pub sub_y: f32,
    /// `KritaCircleMask` constants (see `CircleMaskCoefficients`).
    pub x_coef: f32,
    pub y_coef: f32,
    pub x_fade_coef: f32,
    pub y_fade_coef: f32,
    pub cos_a: f32,
    pub sin_a: f32,
    /// Per-dab alpha (flow x dynamics). Wash applies the stroke opacity once, in the shader's cap.
    pub dab_alpha: f32,
    /// Texture strength after dynamics, clamped to `[0, 1]`.
    pub texture_strength: f32,
    pub flags: u32,
    /// Supersampling grid per axis: 1, 3 or 6.
    pub supersample: u32,
    /// Mask origin before jitter. The texture is sampled in canvas space at `tex + index`.
    pub tex_x: i32,
    pub tex_y: i32,
    /// `KritaGaussMask` constants (see `GaussMaskCoefficients`), used when `FLAG_GAUSS` is set.
    pub gauss_radius: f32,
    pub gauss_y_coef: f32,
    pub gauss_fade_start: f32,
    pub gauss_fade_start_value: f32,
    pub gauss_fade_coeff: f32,
    pub gauss_center: f32,
    pub gauss_alpha_factor: f32,
    pub gauss_distance_factor: f32,
    /// Image tip source size in pixels (`FLAG_IMAGE`).
    pub tip_w: u32,
    pub tip_h: u32,
    /// `1 / max(scale, 0.001)` with `scale = target / tip_w`, as `render_predefined_tip` computes it.
    pub tip_inv_scale: f32,
}

/// Checks the brush settings this prototype paints. Anything else is an error, not a silent fallback.
pub fn check_supported(config: &BrushConfig) -> Result<(), String> {
    if let BrushTipType::Predefined { tip_data, scale, .. } = &config.tip_type {
        check_image_tip(config.diameter, tip_data, *scale)?;
    }
    // Wash and Buildup are both ported. Erase is ported in either mode. Other blend modes still run on CPU.
    if !erases(config) && config.blend_mode != ColorBlendMode::Normal {
        return Err(format!("blend mode {:?} is not ported (only Normal and erase are)", config.blend_mode));
    }
    if let Some(texture) = &config.texture {
        check_texture(texture)?;
    }
    Ok(())
}

/// Whether the stroke erases, as the core engine decides it (`paint_dab_impl`): `is_erase`, or a blend mode of Erase
/// (the preset loader sets `blend_mode` to Erase for erase presets and leaves `is_erase` off).
pub fn erases(config: &BrushConfig) -> bool {
    config.is_erase || config.blend_mode == ColorBlendMode::Erase
}

/// Paper texture: every blend mode and soft form is ported, so only inputs the shader cannot read are refused. A
/// pattern without exactly `width * height` bytes, or a non-finite strength or scale, runs on CPU.
fn check_texture(texture: &TextureConfig) -> Result<(), String> {
    let pattern = texture.pattern.as_ref();
    if pattern.width == 0 || pattern.height == 0 || pattern.bytes.len() != pattern.width as usize * pattern.height as usize {
        return Err(format!("texture pattern {}x{} has {} bytes", pattern.width, pattern.height, pattern.bytes.len()));
    }
    if !texture.strength.is_finite() || !texture.scale.is_finite() {
        return Err(format!("texture strength {} or scale {} is not finite", texture.strength, texture.scale));
    }
    Ok(())
}

/// Image tips: the CPU's `render_predefined_tip` needs a non-empty mask that matches its size, a positive scale and
/// a finite diameter. Anything else is refused, never painted differently.
fn check_image_tip(diameter: f32, tip: &PredefinedTipData, scale: f32) -> Result<(), String> {
    if tip.width == 0 || tip.height == 0 {
        return Err("image tip is empty".into());
    }
    if tip.mask.len() != tip.width as usize * tip.height as usize {
        return Err(format!("image tip mask has {} bytes for {}x{}", tip.mask.len(), tip.width, tip.height));
    }
    if !scale.is_finite() || scale <= 0.0 {
        return Err(format!("image tip scale {scale} is not a positive number"));
    }
    if !diameter.is_finite() {
        return Err(format!("brush diameter {diameter} is not finite"));
    }
    Ok(())
}

/// Refuses an image tip that the device cannot hold in one texture. `max_dim` is the device's
/// `max_texture_dimension_2d`. Auto tips are always fine.
pub fn check_tip_fits(config: &BrushConfig, max_dim: u32) -> Result<(), String> {
    match &config.tip_type {
        BrushTipType::Auto { .. } => Ok(()),
        BrushTipType::Predefined { tip_data, .. } => check_image_tip_size(tip_data, max_dim),
    }
}

/// An image tip must fit one texture of the device: `max_dim` on each side. Larger tips run on CPU.
pub fn check_image_tip_size(tip: &PredefinedTipData, max_dim: u32) -> Result<(), String> {
    if tip.width > max_dim || tip.height > max_dim {
        return Err(format!("image tip {}x{} is larger than the GPU texture limit of {max_dim} px; runs on CPU", tip.width, tip.height));
    }
    Ok(())
}

/// Converts one logged dab. `None` means the CPU paints nothing for it: an image dab with a non-finite angle, whose
/// mask is all zero (NaN compares false and the sample casts to 0).
///
/// The mask geometry repeats `render_auto_brush` (auto) or `render_predefined_tip` (image).
pub fn gpu_dab_from_record(record: &DabRecord, config: &BrushConfig) -> Option<GpuDab> {
    let mut dab = GpuDab {
        blit_x: record.blit_x,
        blit_y: record.blit_y,
        sub_x: record.sub_x,
        sub_y: record.sub_y,
        dab_alpha: record.opacity,
        texture_strength: record.texture_strength,
        tex_x: record.mask_x,
        tex_y: record.mask_y,
        ..GpuDab::zeroed()
    };
    if config.texture.is_some() {
        dab.flags |= FLAG_TEXTURE;
    }
    match &config.tip_type {
        BrushTipType::Auto { .. } => apply_auto_geometry(&mut dab, record, config),
        BrushTipType::Predefined { tip_data, scale, .. } => apply_image_geometry(&mut dab, record, tip_data, *scale)?,
    }
    Some(dab)
}

/// Auto tip: radius from the clamped diameter, box `ceil(2r) + 2`, and the rotation negated (`mask_angle_radians =
/// -angle_radians`) before the Krita mask is built.
fn apply_auto_geometry(dab: &mut GpuDab, record: &DabRecord, config: &BrushConfig) {
    let radius = record.diameter.max(MIN_MASK_DIAMETER_PX) * 0.5;
    let size = (radius * 2.0).ceil() as u32 + 2;
    dab.size_x = size;
    dab.size_y = size;
    match config.auto_mask {
        AutoMaskShape::Circle => {
            let mask = KritaCircleMask::new(radius, record.aspect_ratio, -record.angle_radians, record.softness, config.antialias);
            apply_circle_mask(dab, &mask.coefficients());
        }
        AutoMaskShape::Gauss => {
            let mask = KritaGaussMask::new(radius, record.aspect_ratio, -record.angle_radians, record.softness, config.antialias);
            apply_gauss_mask(dab, &mask.coefficients());
        }
    }
}

/// Image tip, repeating `render_predefined_tip`. `target = diameter * tip scale` is the width the CPU passes. The box
/// is `ceil(target) + 2` wide and `ceil(src_h * scale) + 2` tall (`as usize` saturates, so a negative target gives 2).
/// The box is axis-aligned and does not rotate: a rotated tip is sampled inside it, so its corners are cut, as on the
/// CPU. The shader computes each sample from `tip_inv_scale`, `sub_x`, `sub_y` and the rotation, in the CPU's order.
fn apply_image_geometry(dab: &mut GpuDab, record: &DabRecord, tip: &PredefinedTipData, tip_scale: f32) -> Option<()> {
    if !record.angle_radians.is_finite() {
        return None;
    }
    let target = record.diameter * tip_scale;
    let src_h = tip.height as f32;
    let scale = target / (tip.width as f32).max(1.0);
    dab.size_x = (target.ceil() as usize + 2) as u32;
    dab.size_y = ((src_h * scale).ceil() as usize + 2) as u32;
    dab.tip_w = tip.width;
    dab.tip_h = tip.height;
    dab.tip_inv_scale = 1.0 / scale.max(0.001);
    dab.supersample = 1;
    // The CPU rotates by the negated angle. Below 1e-4 rad it takes the unrotated path, which is the same arithmetic
    // as cos = 1, sin = 0, so the shader uses those values and one formula for both.
    let mask_angle = -record.angle_radians;
    if mask_angle.abs() < 0.0001 {
        (dab.cos_a, dab.sin_a) = (1.0, 0.0);
    } else {
        (dab.cos_a, dab.sin_a) = ((-mask_angle).cos(), (-mask_angle).sin());
    }
    dab.flags |= FLAG_IMAGE;
    Some(())
}

/// Copies the circle falloff constants and the shared flags into `dab`.
fn apply_circle_mask(dab: &mut GpuDab, mask: &CircleMaskCoefficients) {
    dab.x_coef = mask.x_coef;
    dab.y_coef = mask.y_coef;
    dab.x_fade_coef = mask.x_fade_coef;
    dab.y_fade_coef = mask.y_fade_coef;
    dab.cos_a = mask.cos_a;
    dab.sin_a = mask.sin_a;
    dab.supersample = mask.supersample as u32;
    set_mask_flags(dab, mask.empty, mask.antialias);
}

/// Copies the gauss falloff constants and the shared flags into `dab`, and sets `FLAG_GAUSS`.
fn apply_gauss_mask(dab: &mut GpuDab, mask: &GaussMaskCoefficients) {
    dab.gauss_radius = mask.radius;
    dab.gauss_y_coef = mask.y_coef;
    dab.gauss_fade_start = mask.fade_start;
    dab.gauss_fade_start_value = mask.fade_start_value;
    dab.gauss_fade_coeff = mask.fade_coeff;
    dab.gauss_center = mask.center;
    dab.gauss_alpha_factor = mask.alpha_factor;
    dab.gauss_distance_factor = mask.distance_factor;
    dab.cos_a = mask.cos_a;
    dab.sin_a = mask.sin_a;
    dab.supersample = mask.supersample as u32;
    dab.flags |= FLAG_GAUSS;
    set_mask_flags(dab, mask.empty, mask.antialias);
}

/// `FLAG_EMPTY` and `FLAG_ANTIALIAS` are shared by both falloffs.
fn set_mask_flags(dab: &mut GpuDab, empty: bool, antialias: bool) {
    if empty {
        dab.flags |= FLAG_EMPTY;
    }
    if antialias {
        dab.flags |= FLAG_ANTIALIAS;
    }
}

/// Texture offset for the whole stroke. Random offsets depend only on the stroke seed, so a dab index of 0 is fine.
pub fn stroke_texture_offset(texture: &TextureConfig, stroke_seed: u64) -> (i32, i32) {
    texture.resolve_offset(FuzzyDab::new(stroke_seed, 0))
}

/// Pattern gray (0..=255) to the 8-bit mask value after brightness, contrast, invert, neutral point and cutoff.
/// Same table as the core's `texture::mask_lut`, which is private, so it is rebuilt here from the public
/// `mask_value_for_gray`.
pub fn texture_mask_lut(texture: &TextureConfig) -> [u32; 256] {
    std::array::from_fn(|gray| (mask_value_for_gray(gray as u8, texture) * 255.0).round().clamp(0.0, 255.0) as u32)
}

/// The per-pixel cut Subtract removes from the dab alpha, as the shader computes it. Reference for tests.
/// `mask_value` is a table value from `texture_mask_lut`; `strength` is the dab's texture strength.
pub fn subtract_cut(mask_value: u32, strength: f32) -> u32 {
    let strength_steps = (strength * 255.0).round() / 255.0;
    let value = mask_value as f32 / 255.0 + (1.0 - strength_steps);
    (value * 255.0).round().clamp(0.0, 255.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use sketch_core::brush::{PaintingMode, PatternData, TextureBlendMode};
    use sketch_core::brush::texture::apply_texture_to_dab;
    use std::sync::Arc;

    fn record(diameter: f32) -> DabRecord {
        DabRecord {
            x: 10.0,
            y: 10.0,
            time: 0.0,
            pressure: 1.0,
            diameter,
            opacity: 0.5,
            flow: 1.0,
            angle_radians: 0.0,
            aspect_ratio: 1.0,
            mask_x: 5,
            mask_y: 6,
            blit_x: 5,
            blit_y: 6,
            sub_x: 5.0,
            sub_y: 4.5,
            softness: 0.4,
            texture_strength: 0.0,
        }
    }

    fn wash_config() -> BrushConfig {
        BrushConfig { painting_mode: PaintingMode::Wash, ..BrushConfig::default() }
    }

    fn buildup_config() -> BrushConfig {
        BrushConfig { painting_mode: PaintingMode::Buildup, ..BrushConfig::default() }
    }

    #[test]
    fn gpu_dab_is_116_bytes_like_the_wgsl_struct() {
        assert_eq!(std::mem::size_of::<GpuDab>(), 116, "keep in sync with `struct Dab` in shaders/dab.wgsl");
    }

    #[test]
    fn box_and_origin_follow_the_record() {
        let dab = gpu_dab_from_record(&record(10.0), &wash_config()).unwrap();
        assert_eq!((dab.size_x, dab.size_y), (12, 12), "ceil(2 * 5) + 2");
        assert_eq!((dab.blit_x, dab.blit_y, dab.tex_x, dab.tex_y), (5, 6, 5, 6));
        assert_eq!(dab.dab_alpha, 0.5);
        assert_eq!(dab.flags & FLAG_TEXTURE, 0, "no texture configured");
    }

    #[test]
    fn supersample_grid_follows_the_core_rule() {
        let config = wash_config();
        assert_eq!(gpu_dab_from_record(&record(100.0), &config).unwrap().supersample, 1);
        assert_eq!(gpu_dab_from_record(&record(5.0), &config).unwrap().supersample, 3);
        let hard = BrushConfig { antialias: false, ..config };
        assert_eq!(gpu_dab_from_record(&record(5.0), &hard).unwrap().supersample, 1);
    }

    #[test]
    fn zero_and_negative_diameters_clamp_to_one_pixel_without_panicking() {
        for diameter in [0.0_f32, -4.0] {
            let dab = gpu_dab_from_record(&record(diameter), &wash_config()).unwrap();
            assert_eq!(dab.size_x, 3, "radius clamps to 0.5, so ceil(1) + 2");
            assert_eq!(dab.flags & FLAG_EMPTY, 0, "a 1 px dab still paints");
        }
    }

    #[test]
    fn texture_flag_is_set_when_the_stroke_has_a_texture() {
        let texture = TextureConfig { pattern: Arc::new(PatternData::from_grayscale(2, 2, vec![0; 4])), mode: TextureBlendMode::Subtract, ..TextureConfig::default() };
        let config = BrushConfig { texture: Some(texture), ..wash_config() };
        let dab = gpu_dab_from_record(&record(10.0), &config).unwrap();
        assert_ne!(dab.flags & FLAG_TEXTURE, 0);
    }

    #[test]
    fn gauss_dab_sets_gauss_flag_and_zeroes_circle_fields() {
        let config = BrushConfig { auto_mask: AutoMaskShape::Gauss, ..wash_config() };
        let dab = gpu_dab_from_record(&record(10.0), &config).unwrap();
        assert_ne!(dab.flags & FLAG_GAUSS, 0);
        assert!(dab.gauss_radius > 0.0 && dab.gauss_distance_factor > 0.0);
        assert_eq!((dab.x_coef, dab.x_fade_coef), (0.0, 0.0), "circle fields stay zero for a gauss dab");
        let circle = gpu_dab_from_record(&record(10.0), &wash_config()).unwrap();
        assert_eq!(circle.flags & FLAG_GAUSS, 0);
        assert_eq!(circle.gauss_radius, 0.0);
    }

    #[test]
    fn check_supported_accepts_the_sk2_06_shape_and_rejects_the_rest() {
        assert!(check_supported(&wash_config()).is_ok());
        assert!(check_supported(&image_config(2, 2, 1.0)).is_ok(), "image tips are ported");
        assert!(check_supported(&BrushConfig { auto_mask: AutoMaskShape::Gauss, ..wash_config() }).is_ok());
        let buildup = BrushConfig { painting_mode: PaintingMode::Buildup, ..BrushConfig::default() };
        assert!(check_supported(&buildup).is_ok(), "buildup is ported");
        let erase = BrushConfig { is_erase: true, ..wash_config() };
        assert!(check_supported(&erase).is_ok(), "erase is ported, wash and buildup");
        let erase_buildup = BrushConfig { is_erase: true, ..buildup_config() };
        assert!(check_supported(&erase_buildup).is_ok());
        let multiply = BrushConfig { blend_mode: ColorBlendMode::Multiply, ..wash_config() };
        assert!(check_supported(&multiply).unwrap_err().contains("Multiply"), "other blend modes name themselves");
        let erase_any_blend = BrushConfig { is_erase: true, blend_mode: ColorBlendMode::Multiply, ..wash_config() };
        assert!(check_supported(&erase_any_blend).is_ok(), "the CPU ignores blend_mode for erase");
        let erase_preset = BrushConfig { blend_mode: ColorBlendMode::Erase, ..wash_config() };
        assert!(check_supported(&erase_preset).is_ok(), "presets set blend_mode to Erase and leave is_erase off");
        assert!(erases(&erase_preset) && erases(&erase) && !erases(&wash_config()));
        for mode in [TextureBlendMode::Multiply, TextureBlendMode::Subtract, TextureBlendMode::Parallel] {
            for soft in [false, true] {
                let texture = TextureConfig { mode, use_soft_texturing: soft, ..TextureConfig::default() };
                assert!(check_supported(&BrushConfig { texture: Some(texture), ..wash_config() }).is_ok(), "{mode:?} soft {soft}");
            }
        }
        let empty_pattern = TextureConfig { pattern: Arc::new(PatternData::from_grayscale(2, 2, vec![0; 3])), ..TextureConfig::default() };
        assert!(check_supported(&BrushConfig { texture: Some(empty_pattern), ..wash_config() }).unwrap_err().contains("3 bytes"));
        let nan_strength = TextureConfig { strength: f32::NAN, ..TextureConfig::default() };
        assert!(check_supported(&BrushConfig { texture: Some(nan_strength), ..wash_config() }).is_err());
    }

    #[test]
    fn subtract_cut_matches_the_core_texture_path_for_every_gray() {
        for strength in [1.0_f32, 0.3, 0.0] {
            let ramp: Vec<u8> = (0..=255).collect();
            let texture = TextureConfig {
                pattern: Arc::new(PatternData::from_grayscale(256, 1, ramp)),
                mode: TextureBlendMode::Subtract,
                strength,
                brightness: -0.03,
                contrast: 1.46,
                neutral_point: 0.56,
                cutoff_right: 0.996,
                ..TextureConfig::default()
            };
            let lut = texture_mask_lut(&texture);
            for gray in 0..256_usize {
                let mut mask = [255u8];
                apply_texture_to_dab(&mut mask, 1, 1, gray as i32, 0, &texture, 1.0, FuzzyDab::new(0, 0));
                let expected = 255 - subtract_cut(lut[gray], strength) as i32;
                assert_eq!(mask[0] as i32, expected.max(0), "gray {gray}, strength {strength}");
            }
        }
    }

    /// A config whose tip is a `width` x `height` image of solid ink, at the given tip scale.
    fn image_config(width: u32, height: u32, scale: f32) -> BrushConfig {
        let tip = PredefinedTipData { width, height, mask: vec![255; (width * height) as usize], color_data: None };
        let tip_type = BrushTipType::Predefined { tip_data: Arc::new(tip), scale, angle_radians: 0.0 };
        BrushConfig { tip_type, ..wash_config() }
    }

    /// The dab box the CPU rasteriser returns for the same tip, diameter and angle. The GPU box must match it.
    fn cpu_image_box(config: &BrushConfig, record: &DabRecord) -> (usize, usize) {
        let BrushTipType::Predefined { tip_data, scale, .. } = &config.tip_type else { panic!("image config") };
        let mut mask = Vec::new();
        let angle = -record.angle_radians;
        sketch_core::brush::tip::BrushTipRasterizer::new().render_predefined_tip(tip_data, record.diameter * scale, angle, record.sub_x, record.sub_y, &mut mask)
    }

    #[test]
    fn image_box_matches_the_cpu_rasteriser_for_wide_tall_and_degenerate_sizes() {
        for (w, h, scale) in [(40, 20, 1.0), (20, 40, 1.0), (1, 1, 1.0), (2, 1, 0.7), (3, 7, 0.5), (2048, 2048, 0.4)] {
            let config = image_config(w, h, scale);
            for diameter in [-5.0_f32, 0.0, 0.3, 1.0, 9.0, 31.5, 1000.0] {
                for angle in [0.0_f32, 0.00001, 0.3, -2.0] {
                    let record = DabRecord { diameter, angle_radians: angle, sub_x: 0.25, sub_y: 0.75, ..record(diameter) };
                    let dab = gpu_dab_from_record(&record, &config).unwrap();
                    assert_eq!((dab.size_x as usize, dab.size_y as usize), cpu_image_box(&config, &record), "{w}x{h} scale {scale} d {diameter} angle {angle}");
                }
            }
        }
    }

    #[test]
    fn image_dab_sets_image_flags_and_clears_circle_fields() {
        let config = image_config(40, 20, 1.0);
        let axis = gpu_dab_from_record(&DabRecord { angle_radians: 0.00005, ..record(10.0) }, &config).unwrap();
        assert_ne!(axis.flags & FLAG_IMAGE, 0);
        assert_eq!((axis.cos_a, axis.sin_a), (1.0, 0.0), "|angle| < 1e-4 uses the unrotated arithmetic");
        assert_eq!((axis.tip_w, axis.tip_h, axis.supersample), (40, 20, 1));
        assert_eq!((axis.x_coef, axis.gauss_radius), (0.0, 0.0), "falloff fields stay zero for an image dab");
        let rotated = gpu_dab_from_record(&DabRecord { angle_radians: 0.0002, ..record(10.0) }, &config).unwrap();
        assert!((rotated.cos_a * rotated.cos_a + rotated.sin_a * rotated.sin_a - 1.0).abs() < 1e-6);
        assert!(rotated.sin_a.abs() > 0.0, "|angle| >= 1e-4 rotates");
    }

    #[test]
    fn image_dab_with_non_finite_angle_is_dropped_because_cpu_paints_zero() {
        let config = image_config(8, 8, 1.0);
        assert!(gpu_dab_from_record(&DabRecord { angle_radians: f32::NAN, ..record(10.0) }, &config).is_none());
        assert!(gpu_dab_from_record(&DabRecord { angle_radians: f32::INFINITY, ..record(10.0) }, &config).is_none());
    }

    #[test]
    fn image_tip_geometry_refusals_name_the_reason() {
        let bad_mask = BrushTipType::Predefined { tip_data: Arc::new(PredefinedTipData { width: 4, height: 4, mask: vec![0; 15], color_data: None }), scale: 1.0, angle_radians: 0.0 };
        let error = check_supported(&BrushConfig { tip_type: bad_mask, ..wash_config() }).unwrap_err();
        assert!(error.contains("15 bytes"), "{error}");
        let empty = BrushTipType::Predefined { tip_data: Arc::new(PredefinedTipData { width: 0, height: 3, mask: vec![], color_data: None }), scale: 1.0, angle_radians: 0.0 };
        assert!(check_supported(&BrushConfig { tip_type: empty, ..wash_config() }).unwrap_err().contains("empty"));
        for scale in [0.0_f32, -1.0, f32::NAN] {
            assert!(check_supported(&image_config(4, 4, scale)).is_err(), "scale {scale}");
        }
        let nan_diameter = BrushConfig { diameter: f32::NAN, ..image_config(4, 4, 1.0) };
        assert!(check_supported(&nan_diameter).is_err());
    }

    #[test]
    fn image_tip_larger_than_the_device_texture_is_refused_and_the_limit_is_inclusive() {
        let config = image_config(2048, 1, 1.0);
        assert!(check_tip_fits(&config, 2048).is_ok(), "exactly the limit fits");
        assert!(check_tip_fits(&config, 2047).unwrap_err().contains("runs on CPU"));
        let tall = image_config(1, 4097, 1.0);
        assert!(check_tip_fits(&tall, 4096).is_err(), "height counts too");
        assert!(check_tip_fits(&wash_config(), 1).is_ok(), "auto tips have no texture");
    }

    #[test]
    fn stroke_offset_is_fixed_when_not_random() {
        let texture = TextureConfig { offset_x: 7, offset_y: -3, ..TextureConfig::default() };
        assert_eq!(stroke_texture_offset(&texture, 99), (7, -3));
    }
}
