use std::sync::Arc;
use crate::brush::blend::{modulate_texture_alpha, TextureBlendMode};
use crate::brush::fuzzy::{FuzzyDab, FuzzyStream};

/// Raw backing buffer for seamless paper grain / pattern texture.
#[derive(Debug, Clone, PartialEq)]
pub struct PatternData {
    pub width: u32,
    pub height: u32,
    /// Grayscale 8-bit luminance in `[0..255]`.
    pub bytes: Vec<u8>,
}

impl PatternData {
    /// Constructs a pattern from 8-bit grayscale bytes.
    pub fn from_grayscale(width: u32, height: u32, bytes: Vec<u8>) -> Self {
        Self { width, height, bytes }
    }

    /// Constructs a pattern from RGBA8 interleaved bytes, as Krita's `KisTextureMaskInfo` does:
    /// gray = (11R + 16G + 5B) / 32 (integer), then composited over white by alpha, so transparent
    /// pixels read as 255 (no texture effect) instead of black (full erase under Subtract).
    pub fn from_rgba(width: u32, height: u32, rgba_bytes: &[u8]) -> Self {
        let pixel_count = (width * height) as usize;
        let mut bytes = Vec::with_capacity(pixel_count);
        for chunk in rgba_bytes.chunks_exact(4) {
            let gray = (chunk[0] as u32 * 11 + chunk[1] as u32 * 16 + chunk[2] as u32 * 5) / 32;
            let alpha = chunk[3] as f32 / 255.0;
            let over_white = (gray as f32 / 255.0) * alpha + (1.0 - alpha);
            bytes.push((over_white * 255.0).round().clamp(0.0, 255.0) as u8);
        }
        Self { width, height, bytes }
    }
}

/// Krita `KisTextureOptionData` CutoffPolicy: what a pattern value outside [CutoffLeft, CutoffRight] becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextureCutoffPolicy {
    /// 0: no cutoff.
    #[default]
    Off,
    /// 1: the value becomes 0 (no texture effect outside the range).
    Transparent,
    /// 2: the value becomes 1 (full texture effect outside the range).
    Opaque,
}

impl TextureCutoffPolicy {
    /// Maps the Krita integer. Unknown values mean no cutoff, as Krita's `default:` path does.
    pub fn from_krita(value: u8) -> Self {
        match value {
            1 => Self::Transparent,
            2 => Self::Opaque,
            _ => Self::Off,
        }
    }
}

/// Configuration parameters for paper texture modulation matching Krita's `KisTextureOption`.
#[derive(Debug, Clone, PartialEq)]
pub struct TextureConfig {
    /// Shared pointer to the texture pattern buffer.
    pub pattern: Arc<PatternData>,
    /// Scaling multiplier applied to pattern texture coordinates.
    pub scale: f32,
    /// Horizontal offset in canvas pixels. Used when `random_offset_x` is false.
    pub offset_x: i32,
    /// Vertical offset in canvas pixels. Used when `random_offset_y` is false.
    pub offset_y: i32,
    /// Draw `offset_x` once per stroke from the stroke seed instead of using `offset_x`.
    pub random_offset_x: bool,
    /// Draw `offset_y` once per stroke from the stroke seed instead of using `offset_y`.
    pub random_offset_y: bool,
    /// Texture brightness in `[-1.0..1.0]` (default: 0.0). Subtracted from the pattern value before contrast.
    pub brightness: f32,
    /// Texture contrast in `[0.0..2.0]` (default: 1.0). Pivots around 0.5.
    pub contrast: f32,
    /// Krita CutoffLeft / 255, in `[0.0..1.0]` (default: 0.0).
    pub cutoff_left: f32,
    /// Krita CutoffRight / 255, in `[0.0..1.0]` (default: 1.0).
    pub cutoff_right: f32,
    /// Whether the pattern values are inverted (after the Krita `AutoInvertOnErase` XOR is applied at load).
    pub invert: bool,
    /// Krita NeutralPoint in `[0.0..1.0]` (default: 0.5). Remaps the midpoint of the curve.
    pub neutral_point: f32,
    /// What happens to values outside the cutoff range.
    pub cutoff_policy: TextureCutoffPolicy,
    /// Krita UseSoftTexturing: selects the soft form of the Multiply and Subtract formulas.
    pub use_soft_texturing: bool,
    /// Texture blend mode (Multiply, Subtract, Add, Screen, etc.).
    pub mode: TextureBlendMode,
    /// Modulation strength in `[0.0..1.0]` (often modulated by pressure).
    pub strength: f32,
}

impl Default for TextureConfig {
    fn default() -> Self {
        Self {
            pattern: Arc::new(PatternData::from_grayscale(1, 1, vec![255])),
            scale: 1.0,
            offset_x: 0,
            offset_y: 0,
            random_offset_x: false,
            random_offset_y: false,
            brightness: 0.0,
            contrast: 1.0,
            cutoff_left: 0.0,
            cutoff_right: 1.0,
            invert: false,
            neutral_point: 0.5,
            cutoff_policy: TextureCutoffPolicy::Off,
            use_soft_texturing: false,
            mode: TextureBlendMode::Multiply,
            strength: 1.0,
        }
    }
}

impl TextureConfig {
    /// Krita `KisTextureOption::effectiveOffsetX/Y`: the fixed offset, or a per-stroke random one in
    /// `[0, period)` where `period` is the pattern's tile size in canvas pixels. Same seed, same offset.
    pub fn resolve_offset(&self, stroke_fuzzy: FuzzyDab) -> (i32, i32) {
        let period_x = self.pattern.width as f32 * self.scale;
        let period_y = self.pattern.height as f32 * self.scale;
        let x = if self.random_offset_x {
            random_offset(stroke_fuzzy.per_stroke(FuzzyStream::TextureOffsetX), period_x)
        } else {
            self.offset_x
        };
        let y = if self.random_offset_y {
            random_offset(stroke_fuzzy.per_stroke(FuzzyStream::TextureOffsetY), period_y)
        } else {
            self.offset_y
        };
        (x, y)
    }
}

/// Maps a per-stroke value in `[-1, 1)` to an integer in `[0, period)`, as Krita's `generate(0, size)`.
fn random_offset(per_stroke: f32, period: f32) -> i32 {
    let unit = (per_stroke + 1.0) * 0.5;
    (unit * period).floor().clamp(0.0, (period - 1.0).max(0.0)) as i32
}

/// Krita `KisTextureMaskInfo::recalculateMask`, one pattern gray value at a time, in `[0..1]`.
/// Order: subtract brightness, contrast around 0.5, clamp, invert, neutral-point remap, cutoff.
pub fn mask_value_for_gray(gray: u8, config: &TextureConfig) -> f32 {
    let value = gray as f32 / 255.0 - config.brightness;
    let value = ((value - 0.5) * config.contrast + 0.5).clamp(0.0, 1.0);
    let value = if config.invert { 1.0 - value } else { value };
    apply_cutoff(neutral_remap(value, config.neutral_point), config)
}

/// Krita neutral point: two linear pieces, `[0, np] -> [0, 0.5]` and `[np, 1] -> [0.5, 1]`, so no detail
/// clips at either end. `np = 0` and `np = 1` take the one piece that is defined for them.
fn neutral_remap(value: f32, neutral_point: f32) -> f32 {
    let np = neutral_point.clamp(0.0, 1.0);
    if np == 1.0 || (np != 0.0 && value <= np) {
        value / (2.0 * np)
    } else {
        0.5 + (value - np) / (2.0 - 2.0 * np)
    }
}

/// Krita cutoff: values outside `[cutoff_left, cutoff_right]` become 0 or 1 per the policy.
fn apply_cutoff(value: f32, config: &TextureConfig) -> f32 {
    let outside = value < config.cutoff_left || value > config.cutoff_right;
    match (config.cutoff_policy, outside) {
        (TextureCutoffPolicy::Transparent, true) => 0.0,
        (TextureCutoffPolicy::Opaque, true) => 1.0,
        _ => value,
    }
}

/// True when Krita's non-soft Multiply or Subtract multiplies a zero strength into the dab, so a zero
/// strength erases it. Every other combination is the identity at zero strength.
fn zero_strength_erases(config: &TextureConfig) -> bool {
    !config.use_soft_texturing && matches!(config.mode, TextureBlendMode::Multiply | TextureBlendMode::Subtract)
}

/// Per pattern gray value (0..=255): the 8-bit mask byte after the Krita chain (`mask_value_for_gray`).
fn mask_lut(config: &TextureConfig) -> [u8; 256] {
    std::array::from_fn(|gray| (mask_value_for_gray(gray as u8, config) * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// Per-dab table from pattern gray to the value the per-pixel op reads. Multiply and Subtract fold
/// Krita's strength and soft/non-soft formulas into the table, so the pixel loop has no branch on them.
/// The table is built from the 8-bit mask byte `m`, as Krita's alpha8 mask device is.
///
/// - Multiply, non-soft: `m * s`. Soft: `m ∪ (1 - s)` with `a ∪ b = a + b - a*b`.
/// - Subtract, non-soft: `m + (1 - s)`, clamped to 255 (cut). Soft: `m * s`.
/// - Other modes: `m`, and they apply their own strength in `modulate_texture_alpha`.
fn mode_lut(config: &TextureConfig, strength: f32, mask: &[u8; 256]) -> [u8; 256] {
    let soft = config.use_soft_texturing;
    // Krita stores the strength as one byte (scaleToA), so 1 - s is exact in 8 bits.
    let s = (strength * 255.0).round() / 255.0;
    std::array::from_fn(|gray| {
        let m = mask[gray] as f32 / 255.0;
        let value = match (config.mode, soft) {
            (TextureBlendMode::Multiply, false) => m * s,
            (TextureBlendMode::Multiply, true) => m + (1.0 - s) - m * (1.0 - s),
            (TextureBlendMode::Subtract, false) => m + (1.0 - s),
            (TextureBlendMode::Subtract, true) => m * s,
            _ => m,
        };
        (value * 255.0).round().clamp(0.0, 255.0) as u8
    })
}

/// Modulates a dab's alpha mask with paper pattern texture locked to world canvas space.
///
/// In accordance with Krita's `KisTextureOption`:
/// 1. Pattern coordinates tile across the infinite canvas:
///    u = floor((world_x - offset_x) / scale) mod pat_w
///    v = floor((world_y - offset_y) / scale) mod pat_h
/// 2. Each gray value goes through the Krita mask chain (brightness, contrast, invert, neutral point, cutoff).
/// 3. The mode's table (`mode_lut`) gives the per-pixel value, and `modulate_texture_alpha` applies it.
///
/// `stroke_fuzzy` supplies the per-stroke random offset when the config asks for one.
pub fn apply_texture_to_dab(
    dab_mask: &mut [u8],
    dab_w: usize,
    dab_h: usize,
    canvas_origin_x: i32,
    canvas_origin_y: i32,
    config: &TextureConfig,
    dynamic_strength: f32,
    stroke_fuzzy: FuzzyDab,
) {
    let total_strength = (config.strength * dynamic_strength).clamp(0.0, 1.0);
    if !zero_strength_erases(config) && total_strength <= 0.001 {
        return;
    }

    let pat_w = config.pattern.width as isize;
    let pat_h = config.pattern.height as isize;
    if pat_w <= 0 || pat_h <= 0 {
        return;
    }

    let (offset_x, offset_y) = config.resolve_offset(stroke_fuzzy);
    let inv_scale = 1.0 / config.scale.max(0.01);
    let mask_table = mask_lut(config);
    let sample_table = mode_lut(config, total_strength, &mask_table);

    let pat_data = &config.pattern.bytes;
    let pat_w_usize = config.pattern.width as usize;
    let is_unit_scale = (config.scale - 1.0).abs() < 0.001;

    for y in 0..dab_h {
        let world_y = canvas_origin_y + y as i32;
        let dab_row = y * dab_w;

        // Modulo wrapping in world canvas space
        let v = (((world_y - offset_y) as f32 * inv_scale).floor() as isize).rem_euclid(pat_h) as usize;
        let pat_row = v * pat_w_usize;

        if is_unit_scale {
            let mut u = ((canvas_origin_x - offset_x) as isize).rem_euclid(pat_w) as usize;

            for x in 0..dab_w {
                let dab_idx = dab_row + x;
                let current_alpha = dab_mask[dab_idx];
                if current_alpha > 0 {
                    let raw_sample = pat_data[pat_row + u];
                    dab_mask[dab_idx] = modulate_texture_alpha(
                        current_alpha,
                        sample_table[raw_sample as usize],
                        total_strength,
                        config.mode,
                    );
                }

                u += 1;
                if u >= pat_w_usize {
                    u = 0;
                }
            }
        } else {
            for x in 0..dab_w {
                let dab_idx = dab_row + x;
                let current_alpha = dab_mask[dab_idx];
                if current_alpha == 0 {
                    continue;
                }

                let world_x = canvas_origin_x + x as i32;
                let u = (((world_x - offset_x) as f32 * inv_scale).floor() as isize).rem_euclid(pat_w) as usize;
                let raw_sample = pat_data[pat_row + u];

                dab_mask[dab_idx] = modulate_texture_alpha(
                    current_alpha,
                    sample_table[raw_sample as usize],
                    total_strength,
                    config.mode,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_texture_world_tiling() {
        // 2x2 pattern: top row = [0, 255], bottom row = [255, 0]
        let pattern = Arc::new(PatternData::from_grayscale(2, 2, vec![0, 255, 255, 0]));
        let config = TextureConfig {
            pattern,
            scale: 1.0,
            mode: TextureBlendMode::Multiply,
            strength: 1.0,
            ..Default::default()
        };

        let mut dab = vec![255u8; 4]; // 2x2 dab
        // Place dab at canvas origin (0, 0)
        apply_texture_to_dab(&mut dab, 2, 2, 0, 0, &config, 1.0, FuzzyDab::new(1, 0));

        // Under Multiply, dab[0] with pattern[0]=0 gives 0
        assert_eq!(dab[0], 0);
        // dab[1] with pattern[1]=255 gives 255
        assert_eq!(dab[1], 255);
        // dab[2] with pattern[2]=255 gives 255
        assert_eq!(dab[2], 255);
        // dab[3] with pattern[3]=0 gives 0
        assert_eq!(dab[3], 0);
    }

    #[test]
    fn test_from_rgba_composites_transparent_over_white() {
        // Krita Squares08 layout: transparent (0,0,0,0) and opaque black (0,0,0,255) pixels.
        let pattern = PatternData::from_rgba(2, 1, &[0, 0, 0, 0, 0, 0, 0, 255]);
        assert_eq!(pattern.bytes, vec![255, 0]);
    }

    #[test]
    fn test_from_rgba_uses_krita_gray_weights_and_half_alpha() {
        // Pure red full alpha: gray = 255 * 11 / 32 = 87. Black at half alpha: 255 * 0.5 = 128.
        let pattern = PatternData::from_rgba(2, 1, &[255, 0, 0, 255, 0, 0, 0, 128]);
        assert_eq!(pattern.bytes, vec![87, 127]);
    }

    #[test]
    fn test_from_rgba_empty_and_zero_size() {
        assert!(PatternData::from_rgba(0, 0, &[]).bytes.is_empty());
        assert!(PatternData::from_rgba(2, 1, &[]).bytes.is_empty());
    }

    /// Ghost Lines texture (`c) SK2-07 Ghost Lines.kpp`): Subtract, brightness -0.07, contrast 1.47,
    /// neutral point 0.62, cutoff 0..254 (no policy), not inverted.
    fn ghost_config(strength: f32) -> TextureConfig {
        TextureConfig {
            pattern: Arc::new(PatternData::from_grayscale(256, 1, (0..=255u8).collect())),
            brightness: -0.07,
            contrast: 1.47,
            neutral_point: 0.62,
            cutoff_right: 254.0 / 255.0,
            mode: TextureBlendMode::Subtract,
            strength,
            ..Default::default()
        }
    }

    #[test]
    fn default_mask_chain_is_identity() {
        let lut = mask_lut(&TextureConfig::default());
        assert!((0..=255usize).all(|gray| lut[gray] == gray as u8));
    }

    #[test]
    fn brightness_is_subtracted_before_contrast() {
        // Krita: value = gray/255 - brightness, then (value - 0.5) * contrast + 0.5.
        let config = TextureConfig { brightness: 0.5, contrast: 2.0, ..Default::default() };
        // gray 255 -> 1.0 - 0.5 = 0.5 -> (0)*2 + 0.5 = 0.5
        assert!((mask_value_for_gray(255, &config) - 0.5).abs() < 1e-6);
        // gray 0 -> -0.5 -> clamped to 0 before contrast -> 0
        assert_eq!(mask_value_for_gray(0, &config), 0.0);
        // A positive brightness darkens: gray 128 goes below 128 (negative brightness lifts it).
        let dark = TextureConfig { brightness: 0.1, ..Default::default() };
        let lifted = TextureConfig { brightness: -0.1, ..Default::default() };
        assert!(mask_lut(&dark)[128] < 128 && mask_lut(&lifted)[128] > 128);
    }

    #[test]
    fn invert_flips_the_mask_value() {
        let config = TextureConfig { invert: true, ..Default::default() };
        assert_eq!(mask_lut(&config)[0], 255);
        assert_eq!(mask_lut(&config)[255], 0);
    }

    #[test]
    fn neutral_point_remaps_both_halves_linearly() {
        // np = 0.62: value 0.31 -> 0.31 / 1.24 = 0.25; value 0.81 -> 0.5 + 0.19 / 0.76 = 0.75.
        assert!((neutral_remap(0.31, 0.62) - 0.25).abs() < 1e-6);
        assert!((neutral_remap(0.81, 0.62) - 0.75).abs() < 1e-6);
        // Edges: np 0 maps to the upper half only, np 1 to the lower half only, and both keep 0 and 1.
        assert!((neutral_remap(0.0, 0.0) - 0.5).abs() < 1e-6 && (neutral_remap(1.0, 0.0) - 1.0).abs() < 1e-6);
        assert!((neutral_remap(0.5, 1.0) - 0.25).abs() < 1e-6 && (neutral_remap(1.0, 1.0) - 0.5).abs() < 1e-6);
        // Out-of-range neutral points clamp to [0, 1].
        assert!((neutral_remap(0.31, 2.0) - 0.155).abs() < 1e-6);
    }

    #[test]
    fn cutoff_policy_sets_outside_values_to_zero_or_one() {
        let transparent = TextureConfig {
            cutoff_left: 0.25, cutoff_right: 0.75, cutoff_policy: TextureCutoffPolicy::Transparent, ..Default::default()
        };
        let opaque = TextureConfig { cutoff_policy: TextureCutoffPolicy::Opaque, ..transparent.clone() };
        let off = TextureConfig { cutoff_policy: TextureCutoffPolicy::Off, ..transparent.clone() };
        assert_eq!(mask_lut(&transparent)[0], 0);
        assert_eq!(mask_lut(&transparent)[255], 0);
        assert_eq!(mask_lut(&transparent)[128], 128);
        assert_eq!(mask_lut(&opaque)[0], 255);
        assert_eq!(mask_lut(&off)[0], 0);
        assert_eq!(TextureCutoffPolicy::from_krita(7), TextureCutoffPolicy::Off);
    }

    #[test]
    fn ghost_lines_mask_chain_matches_krita_formula() {
        // Hand-computed from Krita: gray 64 -> 0.2510 (brightness) -> contrast 0.1915 ... -> np remap -> 49/255.
        let lut = mask_lut(&ghost_config(1.0));
        assert_eq!(lut[0], 0);
        assert_eq!(lut[64], 49);
        assert_eq!(lut[128], 125);
        assert_eq!(lut[200], 255);
        assert_eq!(lut[255], 255);
    }

    #[test]
    fn subtract_non_soft_uses_cut_m_plus_one_minus_strength() {
        // Ghost Lines, dab alpha 255. cut = m + (1 - s) with m from the mask chain above.
        let mut dab = [255u8; 4];
        let pattern = Arc::new(PatternData::from_grayscale(4, 1, vec![0, 64, 128, 255]));
        let config = TextureConfig { pattern, ..ghost_config(1.0) };
        apply_texture_to_dab(&mut dab, 4, 1, 0, 0, &config, 1.0, FuzzyDab::new(1, 0));
        assert_eq!(dab, [255, 206, 130, 0]);

        let mut half = [255u8; 4];
        let config = TextureConfig { pattern: Arc::new(PatternData::from_grayscale(4, 1, vec![0, 64, 128, 255])), ..ghost_config(0.5) };
        apply_texture_to_dab(&mut half, 4, 1, 0, 0, &config, 1.0, FuzzyDab::new(1, 0));
        assert_eq!(half, [128, 79, 3, 0]);
    }

    #[test]
    fn subtract_strength_zero_cuts_everything_when_not_soft() {
        // Non-soft Subtract: cut = m + 1 at s = 0, which clamps the dab to 0 (Krita erases at zero strength).
        let mut dab = [200u8; 2];
        let config = TextureConfig { pattern: Arc::new(PatternData::from_grayscale(2, 1, vec![0, 255])), strength: 0.0, ..ghost_config(0.0) };
        apply_texture_to_dab(&mut dab, 2, 1, 0, 0, &config, 1.0, FuzzyDab::new(1, 0));
        assert_eq!(dab, [0, 0]);
    }

    #[test]
    fn subtract_soft_uses_cut_m_times_strength() {
        // Soft Subtract: cut = m * s. At s = 1 the cut equals the mask value; at s = 0 nothing is cut.
        let pattern = Arc::new(PatternData::from_grayscale(2, 1, vec![0, 255]));
        let soft = TextureConfig { pattern: pattern.clone(), use_soft_texturing: true, ..ghost_config(1.0) };
        let mut dab = [255u8; 2];
        apply_texture_to_dab(&mut dab, 2, 1, 0, 0, &soft, 1.0, FuzzyDab::new(1, 0));
        assert_eq!(dab, [255, 0]);
        let soft_zero = TextureConfig { strength: 0.0, ..soft };
        let mut kept = [255u8; 2];
        apply_texture_to_dab(&mut kept, 2, 1, 0, 0, &soft_zero, 1.0, FuzzyDab::new(1, 0));
        assert_eq!(kept, [255, 255]);
    }

    #[test]
    fn multiply_non_soft_and_soft_follow_krita() {
        let pattern = Arc::new(PatternData::from_grayscale(2, 1, vec![0, 255]));
        let base = TextureConfig { pattern, strength: 0.5, ..Default::default() };
        // Non-soft: m * s -> 255 * 0.5 = 128 for white, 0 for black.
        let mut hard = [255u8; 2];
        apply_texture_to_dab(&mut hard, 2, 1, 0, 0, &base, 1.0, FuzzyDab::new(1, 0));
        assert_eq!(hard, [0, 128]);
        // Soft: m ∪ (1 - s) with s = 128/255 (byte), so 1 - s = 127/255: white stays 255, black gives 127.
        let soft = TextureConfig { use_soft_texturing: true, ..base.clone() };
        let mut kept = [255u8; 2];
        apply_texture_to_dab(&mut kept, 2, 1, 0, 0, &soft, 1.0, FuzzyDab::new(1, 0));
        assert_eq!(kept, [127, 255]);
    }

    #[test]
    fn strength_zero_is_identity_for_soft_multiply_and_other_modes() {
        let pattern = Arc::new(PatternData::from_grayscale(1, 1, vec![0]));
        let soft = TextureConfig { pattern: pattern.clone(), use_soft_texturing: true, strength: 0.0, ..Default::default() };
        let mut dab = [77u8];
        apply_texture_to_dab(&mut dab, 1, 1, 0, 0, &soft, 1.0, FuzzyDab::new(1, 0));
        assert_eq!(dab, [77]);
        let darken = TextureConfig { mode: TextureBlendMode::Darken, strength: 0.0, pattern, ..Default::default() };
        apply_texture_to_dab(&mut dab, 1, 1, 0, 0, &darken, 1.0, FuzzyDab::new(1, 0));
        assert_eq!(dab, [77]);
    }

    #[test]
    fn dynamic_strength_above_one_is_clamped() {
        let pattern = Arc::new(PatternData::from_grayscale(1, 1, vec![0]));
        let config = TextureConfig { pattern, ..Default::default() };
        let mut dab = [200u8];
        apply_texture_to_dab(&mut dab, 1, 1, 0, 0, &config, 5.0, FuzzyDab::new(1, 0));
        assert_eq!(dab, [0]);
    }

    #[test]
    fn fixed_offset_shifts_the_sample_and_random_offset_is_per_stroke() {
        let pattern = Arc::new(PatternData::from_grayscale(4, 1, vec![0, 0, 255, 255]));
        let shifted = TextureConfig { pattern: pattern.clone(), offset_x: 2, ..Default::default() };
        assert_eq!(shifted.resolve_offset(FuzzyDab::new(1, 0)), (2, 0));
        let mut dab = [255u8; 4];
        apply_texture_to_dab(&mut dab, 4, 1, 0, 0, &TextureConfig { mode: TextureBlendMode::Multiply, ..shifted }, 1.0, FuzzyDab::new(1, 0));
        // Sample at x - 2 wraps: x=0 -> 2 (255), x=1 -> 3 (255), x=2 -> 0 (0), x=3 -> 1 (0).
        assert_eq!(dab, [255, 255, 0, 0]);

        let random = TextureConfig { pattern, random_offset_x: true, random_offset_y: true, ..Default::default() };
        let first = random.resolve_offset(FuzzyDab::new(9, 0));
        assert_eq!(first, random.resolve_offset(FuzzyDab::new(9, 500)), "same stroke seed, same offset for every dab");
        assert!((0..4).contains(&first.0) && (0..4).contains(&first.1), "offset stays inside one tile");
    }

    #[test]
    fn random_offset_stays_in_range_for_edge_values() {
        assert_eq!(random_offset(-1.0, 10.0), 0);
        assert_eq!(random_offset(0.999_999, 10.0), 9);
        assert_eq!(random_offset(0.0, 0.0), 0);
    }
}
