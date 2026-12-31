//! CPU side of the GPU dab list: turns the core's `DabRecord` log into `GpuDab` instances.
//!
//! The core computes every dab's position, size, angle, flow and texture strength (the dynamics
//! live there). This module only reshapes those values, plus the constants the shader needs
//! (`KritaCircleMask::coefficients`, the texture cut table). Nothing here re-derives dynamics.

use bytemuck::{Pod, Zeroable};
use sketch_core::brush::krita_mask::{AutoMaskShape, KritaCircleMask};
use sketch_core::brush::texture::{mask_value_for_gray, TextureConfig};
use sketch_core::brush::tip::BrushTipType;
use sketch_core::brush::{BrushConfig, ColorBlendMode, DabRecord, FuzzyDab, PaintingMode, TextureBlendMode};

/// Same floor as `MIN_MASK_DIAMETER_PX` in the core engine: a dab is never narrower than 1 px.
const MIN_MASK_DIAMETER_PX: f32 = 1.0;

/// Bit set in `GpuDab::flags`: the mask has no usable extent and paints nothing.
pub const FLAG_EMPTY: u32 = 1;
/// Bit set in `GpuDab::flags`: anti-aliased falloff (fade pushed out by one pixel).
pub const FLAG_ANTIALIAS: u32 = 2;
/// Bit set in `GpuDab::flags`: the stroke has a paper texture, so the shader applies the cut.
pub const FLAG_TEXTURE: u32 = 4;

/// One dab as the shader reads it. Every field is 4 bytes, so the layout matches the WGSL struct `Dab`
/// (72 bytes, no padding). Keep the field order in sync with `shaders/dab.wgsl`.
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
}

/// Checks the brush settings this prototype paints. Anything else is an error, not a silent fallback.
pub fn check_supported(config: &BrushConfig) -> Result<(), String> {
    match &config.tip_type {
        BrushTipType::Auto { .. } => {}
        BrushTipType::Predefined { .. } => return Err("image tips are not ported to the GPU prototype".into()),
    }
    if config.auto_mask != AutoMaskShape::Circle {
        return Err("only the circle auto mask is ported (gauss is not)".into());
    }
    if config.painting_mode != PaintingMode::Wash {
        return Err("only Wash painting is ported (Buildup is not)".into());
    }
    if config.is_erase || config.blend_mode != ColorBlendMode::Normal {
        return Err("only Normal blend, not erase, is ported".into());
    }
    if let Some(texture) = &config.texture {
        if texture.mode != TextureBlendMode::Subtract || texture.use_soft_texturing {
            return Err("only the non-soft Subtract texture is ported".into());
        }
    }
    Ok(())
}

/// Converts one logged dab. Returns `None` only for a dab the core would never paint at all.
///
/// The mask geometry repeats `render_auto_brush`: radius from the clamped diameter, box `ceil(2r) + 2`,
/// and the rotation negated (`mask_angle_radians = -angle_radians`) before the Krita mask is built.
pub fn gpu_dab_from_record(record: &DabRecord, config: &BrushConfig) -> Option<GpuDab> {
    let radius = record.diameter.max(MIN_MASK_DIAMETER_PX) * 0.5;
    let size = (radius * 2.0).ceil() as u32 + 2;
    let mask = KritaCircleMask::new(radius, record.aspect_ratio, -record.angle_radians, record.softness, config.antialias).coefficients();
    let mut flags = 0;
    if mask.empty {
        flags |= FLAG_EMPTY;
    }
    if mask.antialias {
        flags |= FLAG_ANTIALIAS;
    }
    if config.texture.is_some() {
        flags |= FLAG_TEXTURE;
    }
    Some(GpuDab {
        blit_x: record.blit_x,
        blit_y: record.blit_y,
        size_x: size,
        size_y: size,
        sub_x: record.sub_x,
        sub_y: record.sub_y,
        x_coef: mask.x_coef,
        y_coef: mask.y_coef,
        x_fade_coef: mask.x_fade_coef,
        y_fade_coef: mask.y_fade_coef,
        cos_a: mask.cos_a,
        sin_a: mask.sin_a,
        dab_alpha: record.opacity,
        texture_strength: record.texture_strength,
        flags,
        supersample: mask.supersample as u32,
        tex_x: record.mask_x,
        tex_y: record.mask_y,
    })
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
    use sketch_core::brush::{PatternData, PaintingMode};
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
    fn check_supported_accepts_the_sk2_06_shape_and_rejects_the_rest() {
        assert!(check_supported(&wash_config()).is_ok());
        let buildup = BrushConfig { painting_mode: PaintingMode::Buildup, ..BrushConfig::default() };
        assert!(check_supported(&buildup).is_err());
        let erase = BrushConfig { is_erase: true, ..wash_config() };
        assert!(check_supported(&erase).is_err());
        let multiply = TextureConfig { mode: TextureBlendMode::Multiply, ..TextureConfig::default() };
        assert!(check_supported(&BrushConfig { texture: Some(multiply), ..wash_config() }).is_err());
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

    #[test]
    fn stroke_offset_is_fixed_when_not_random() {
        let texture = TextureConfig { offset_x: 7, offset_y: -3, ..TextureConfig::default() };
        assert_eq!(stroke_texture_offset(&texture, 99), (7, -3));
    }
}
