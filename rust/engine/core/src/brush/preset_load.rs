//! Turns a parsed Krita preset into the `BrushConfig` the native engine paints with.
//!
//! Pure mapping: the caller reads the tip and pattern files and passes their bytes in.
//! Everything the preset describes is overwritten. Only the app-level settings from the
//! base config (color, pressure LUT, smoothing, erase) carry over. An Auto tip's `antialiasEdges`
//! and mask id come from the preset, as in Krita.
//! Anything in the preset that is not applied is listed in `LoadedBrush::ignored`.

use std::sync::Arc;

use super::blend::{ColorBlendMode, TextureBlendMode};
use super::config::{BrushConfig, PaintingMode};
use super::dynamics::{
    BrushDynamicsConfig, DynamicsCalculationMode, DynamicsCurve, PropertyDynamicsConfig,
    SensorDynamicsMapping, SensorType,
};
use super::kpp::{CurveOption, CurvePoint, KppSettings, OptionKind, SpacingPair, Texture, Tip, TipShape};
use super::krita_mask::AutoMaskShape;
use super::resource::{parse_gbr, parse_gih_width, parse_pat};
use super::scatter::ScatterConfig;
use super::tip::{BrushTipType, PredefinedTipData};
use super::texture::{PatternData, TextureConfig, TextureCutoffPolicy};

/// The only Krita engine this loader maps. Other engines keep the current brush.
const PIXEL_PAINTOP: &str = "paintbrush";
/// Used when the preset has no usable tip, matching `rust/app/src/preset_dto.rs`.
const FALLBACK_DIAMETER: f32 = 20.0;
const FALLBACK_SPACING: f32 = 0.1;
/// Limits for the diameter. Below 0.01 px nothing is visible; above 4096 px a single dab is too costly.
const MIN_DIAMETER: f32 = 0.01;
const MAX_DIAMETER: f32 = 4096.0;
/// The engine clamps spacing to this range, so the loader does too.
const MIN_SPACING: f32 = 0.01;
const MAX_SPACING: f32 = 10.0;
/// Largest tip or pattern image side accepted, the same limit as `.gbr` files.
const MAX_IMAGE_SIDE: u32 = 16384;
/// Curve options that map onto an engine parameter, in the order they are applied.
const CURVE_KINDS: [OptionKind; 8] = [
    OptionKind::Size,
    OptionKind::Opacity,
    OptionKind::Flow,
    OptionKind::Rotation,
    OptionKind::Softness,
    OptionKind::Spacing,
    OptionKind::Ratio,
    OptionKind::TextureStrength,
];

/// A file the caller has read: its file name and its bytes.
pub type AssetFile = (String, Vec<u8>);

/// Files referenced by a preset. Each is `None` when the caller could not find it.
#[derive(Debug, Clone, Default)]
pub struct BrushAssets {
    pub tip: Option<AssetFile>,
    pub pattern: Option<AssetFile>,
}

/// Result of loading a preset.
#[derive(Debug, Clone)]
pub struct LoadedBrush {
    pub paintop_id: String,
    /// False when the preset uses an engine this app cannot paint with.
    pub engine_supported: bool,
    pub config: BrushConfig,
    /// One short, human-readable line per setting that was not applied.
    pub ignored: Vec<String>,
    /// The Krita sensor curves behind `config.dynamics`, as the file wrote them, for the Studio to show.
    pub dynamics_curves: Vec<SensorCurve>,
    /// Both spacing values the tip stores. `config.spacing` is the one in use.
    pub spacing_pair: SpacingPair,
    /// Options the engine applies to the dabs, in `OptionKind::ALL` order. See `painted_options`.
    pub painted: Vec<OptionKind>,
}

/// One Krita sensor curve of a dynamics option. `param` is the engine parameter name (`size`, `opacity`, ...).
#[derive(Debug, Clone, PartialEq)]
pub struct SensorCurve {
    pub param: &'static str,
    pub calculation_mode: DynamicsCalculationMode,
    pub sensor: SensorType,
    /// Control points as in the file. Empty means linear.
    pub points: Vec<CurvePoint>,
}

/// Builds the engine config for `settings`. `base` supplies the app-level settings only.
pub fn load_brush(settings: &KppSettings, base: &BrushConfig, assets: &BrushAssets) -> LoadedBrush {
    if settings.paintop_id != PIXEL_PAINTOP {
        return unsupported_engine(settings, base);
    }
    let mut ignored = Vec::new();
    let mut config = reset_preset_fields(base);
    apply_tip(settings.tip.as_ref(), assets.tip.as_ref(), &mut config, &mut ignored);
    config.opacity = strength_or_one(settings, OptionKind::Opacity);
    config.flow = strength_or_one(settings, OptionKind::Flow);
    config.painting_mode = painting_mode(settings);
    // Krita CompositeOp `erase` (destination-out) is the preset's eraser; the engine blends it as Erase.
    if settings.erase {
        config.blend_mode = ColorBlendMode::Erase;
    }
    let image_tip = matches!(config.tip_type, BrushTipType::Predefined { .. });
    let (dynamics, dynamics_curves) = build_dynamics(settings, image_tip, &mut ignored);
    config.dynamics = dynamics;
    config.texture = apply_texture(settings.texture.as_ref(), settings.option(OptionKind::TextureStrength), assets.pattern.as_ref(), settings.erase, &mut ignored);
    config.scatter = build_scatter(settings, &mut ignored);
    note_unapplied(settings, &mut ignored);
    let painted = painted_options(settings, &config);
    LoadedBrush { paintop_id: settings.paintop_id.clone(), engine_supported: true, config, ignored, dynamics_curves, spacing_pair: SpacingPair::default(), painted }
}

fn unsupported_engine(settings: &KppSettings, base: &BrushConfig) -> LoadedBrush {
    LoadedBrush {
        paintop_id: settings.paintop_id.clone(),
        engine_supported: false,
        config: base.clone(),
        ignored: vec![format!("engine {} is not supported; kept the current brush", settings.paintop_id)],
        dynamics_curves: Vec::new(),
        spacing_pair: SpacingPair::default(),
        painted: Vec::new(),
    }
}

/// The options whose value reaches the dabs. Size, spacing and rotation are always applied (diameter, step and
/// angle). Softness and ratio are applied on auto tips, or through their curve. Opacity and flow when the file stores
/// them. Scatter when checked. Texture strength when a texture is applied. Any other curve with a mapping counts too.
fn painted_options(settings: &KppSettings, config: &BrushConfig) -> Vec<OptionKind> {
    let auto_tip = matches!(config.tip_type, BrushTipType::Auto { .. });
    OptionKind::ALL
        .into_iter()
        .filter(|&kind| match kind {
            OptionKind::Size | OptionKind::Spacing | OptionKind::Rotation => true,
            OptionKind::Softness => auto_tip || has_mappings(&config.dynamics, kind),
            OptionKind::Ratio => auto_tip || has_mappings(&config.dynamics, kind),
            OptionKind::Opacity | OptionKind::Flow => settings.option(kind).is_some() || has_mappings(&config.dynamics, kind),
            OptionKind::Scatter => config.scatter.enabled,
            OptionKind::TextureStrength => config.texture.is_some(),
        })
        .collect()
}

fn has_mappings(dynamics: &BrushDynamicsConfig, kind: OptionKind) -> bool {
    let property = match kind {
        OptionKind::Size => &dynamics.size,
        OptionKind::Opacity => &dynamics.opacity,
        OptionKind::Flow => &dynamics.flow,
        OptionKind::Rotation => &dynamics.angle,
        OptionKind::Softness => &dynamics.softness,
        OptionKind::Spacing => &dynamics.spacing,
        OptionKind::Ratio => &dynamics.ratio,
        OptionKind::TextureStrength => &dynamics.texture_strength,
        OptionKind::Scatter => return false,
    };
    !property.mappings.is_empty()
}

/// Copies `base` and clears every field the preset describes, so nothing leaks from the previous brush.
fn reset_preset_fields(base: &BrushConfig) -> BrushConfig {
    BrushConfig {
        auto_spacing: false,
        size_by_pressure: false,
        opacity_by_pressure: false,
        texture_by_pressure: false,
        blend_mode: ColorBlendMode::Normal,
        texture: None,
        dynamics: BrushDynamicsConfig::default(),
        // The Studio pressure curve belongs to the brush it was drawn for. It is cleared on every load.
        pressure_lut: None,
        opacity: 1.0,
        flow: 1.0,
        ..base.clone()
    }
}

/// Krita `KisPaintingModeOptionData::read`: only the value 1 is build-up; any other stored value is wash.
/// A preset with no `PaintOpAction` is build-up, as Krita treats it (`paintIncremental`, kis_brush_based_paintop_settings.cpp:72).
fn painting_mode(settings: &KppSettings) -> PaintingMode {
    match settings.paint_op_action {
        None | Some(1) => PaintingMode::Buildup,
        Some(_) => PaintingMode::Wash,
    }
}

fn strength_or_one(settings: &KppSettings, kind: OptionKind) -> f32 {
    settings.option(kind).map_or(1.0, |option| unit(option.strength, 1.0))
}

// ---------------------------------------------------------------------------
// Tip
// ---------------------------------------------------------------------------

fn apply_tip(tip: Option<&Tip>, asset: Option<&AssetFile>, config: &mut BrushConfig, ignored: &mut Vec<String>) {
    let Some(tip) = tip else {
        return round_fallback(config, 0.0, FALLBACK_SPACING, FALLBACK_DIAMETER, "no brush tip; shown as round", ignored);
    };
    config.auto_spacing = tip.auto_spacing;
    match &tip.shape {
        TipShape::Auto { diameter, ratio, hfade, vfade, mask_id, antialias, .. } => {
            apply_auto_tip(tip, (*diameter, *ratio, *hfade, *vfade), mask_id, *antialias, config, ignored)
        }
        TipShape::Predefined { filename, scale, .. } => {
            apply_image_tip(tip, filename, *scale, asset, config, ignored)
        }
    }
}

/// Auto tip: a generated ellipse. `hfade` is Krita's edge fade, so `softness = 1 - hfade`.
/// Only the horizontal fade is used, because the engine has a single softness value.
fn apply_auto_tip(tip: &Tip, shape: (f32, f32, f32, f32), mask_id: &str, antialias: bool, config: &mut BrushConfig, ignored: &mut Vec<String>) {
    let (diameter, ratio, hfade, vfade) = shape;
    config.auto_mask = auto_mask_for_id(mask_id, ignored);
    config.antialias = antialias;
    let fade = unit(hfade, 1.0);
    config.diameter = clamp_diameter(diameter);
    config.tip_type = BrushTipType::Auto {
        aspect_ratio: finite_or(ratio, 1.0).clamp(0.01, 1.0),
        angle_radians: finite_or(tip.angle, 0.0),
    };
    config.softness = 1.0 - fade;
    config.spacing = clamp_spacing(tip.spacing);
    if (hfade - vfade).abs() > 1e-6 {
        ignored.push("vertical fade differs from horizontal; only horizontal fade is used".to_string());
    }
}

/// Krita `MaskGenerator` id to the engine's edge profile. `default` is the circle and `gauss` is the
/// erf profile. Other ids (for example `soft`, a curve) are not ported yet, so they are drawn as a circle and listed as ignored.
fn auto_mask_for_id(mask_id: &str, ignored: &mut Vec<String>) -> AutoMaskShape {
    match mask_id {
        "default" => AutoMaskShape::Circle,
        "gauss" => AutoMaskShape::Gauss,
        other => {
            ignored.push(format!("mask id \"{other}\" is not supported; drawn as a circle"));
            AutoMaskShape::Circle
        }
    }
}

/// Image tip: a `.gbr` or `.png` stamp. Krita sizes it as `scale * image width`.
/// The scale is folded into `diameter` and the tip's own scale is 1.0, so it is applied once.
fn apply_image_tip(tip: &Tip, filename: &str, scale: f32, asset: Option<&AssetFile>, config: &mut BrushConfig, ignored: &mut Vec<String>) {
    let angle = finite_or(tip.angle, 0.0);
    let spacing = clamp_spacing(tip.spacing);
    match load_image_tip(filename, asset) {
        Ok(tip_data) => {
            let scale = positive_or(scale, 1.0);
            config.diameter = clamp_diameter(scale * tip_data.width as f32);
            config.tip_type = BrushTipType::Predefined { tip_data: Arc::new(tip_data), scale: 1.0, angle_radians: angle };
            config.softness = 0.0;
            config.spacing = spacing;
        }
        Err(reason) => {
            let diameter = gih_round_diameter(filename, asset, scale).unwrap_or(FALLBACK_DIAMETER);
            round_fallback(config, angle, spacing, diameter, &reason, ignored);
        }
    }
}

/// Round diameter for a `.gih` tip the engine cannot paint yet: Krita's `scale * cellwidth`, so the
/// round stand-in matches the size Krita shows. `None` for other files or when the asset is missing or unreadable.
fn gih_round_diameter(filename: &str, asset: Option<&AssetFile>, scale: f32) -> Option<f32> {
    if extension(filename) != "gih" {
        return None;
    }
    let (_, bytes) = matching_asset(filename, asset)?;
    let width = parse_gih_width(bytes)?;
    Some(clamp_diameter(positive_or(scale, 1.0) * width as f32))
}

fn load_image_tip(filename: &str, asset: Option<&AssetFile>) -> Result<PredefinedTipData, String> {
    let (name, bytes) = matching_asset(filename, asset)
        .ok_or_else(|| format!("tip file {} is missing; shown as round", base_name(filename)))?;
    decode_tip_file(name, bytes).map_err(|reason| {
        if extension(name) == "gbr" || extension(name) == "png" {
            unreadable(name, &reason)
        } else {
            reason
        }
    })
}

/// Decodes a predefined tip file (`.gbr` or `.png`) by its name. Shared by the engine loader and the Studio preview.
/// Errors name the file's problem only: the loader adds its own "shown as round" wording around it.
pub fn decode_tip_file(name: &str, bytes: &[u8]) -> Result<PredefinedTipData, String> {
    match extension(name).as_str() {
        "gbr" => parse_gbr(bytes).map(|(tip, _)| tip),
        "png" => {
            let (width, height, rgba) = decode_png_rgba(bytes)?;
            Ok(PredefinedTipData::from_rgba(width, height, &rgba))
        }
        _ => Err(format!("tip file {} is not supported (only .gbr and .png); shown as round", base_name(name))),
    }
}

fn unreadable(name: &str, reason: &str) -> String {
    format!("tip file {} could not be read ({reason}); shown as round", base_name(name))
}

/// Round, unrotated tip used when the preset's tip cannot be shown.
fn round_fallback(config: &mut BrushConfig, angle: f32, spacing: f32, diameter: f32, reason: &str, ignored: &mut Vec<String>) {
    config.diameter = diameter;
    config.tip_type = BrushTipType::Auto { aspect_ratio: 1.0, angle_radians: angle };
    config.softness = 0.0;
    config.spacing = spacing;
    ignored.push(reason.to_string());
}

/// Returns the asset only if its file name matches the one the preset names.
fn matching_asset<'a>(filename: &str, asset: Option<&'a AssetFile>) -> Option<(&'a str, &'a [u8])> {
    let (name, bytes) = asset?;
    base_name(name).eq_ignore_ascii_case(base_name(filename)).then_some((name.as_str(), bytes.as_slice()))
}

// ---------------------------------------------------------------------------
// Image decoding
// ---------------------------------------------------------------------------

/// Decodes a PNG to RGBA8 with gray, gray+alpha and RGB expanded to four channels.
/// Returns `(width, height, rgba bytes)`.
fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let size = reader.output_buffer_size().ok_or_else(|| "image is too large to decode".to_string())?;
    let mut buffer = vec![0; size];
    let frame = reader.next_frame(&mut buffer).map_err(|error| error.to_string())?;
    if frame.width > MAX_IMAGE_SIDE || frame.height > MAX_IMAGE_SIDE {
        return Err(format!("image is {}x{}, larger than {MAX_IMAGE_SIDE}", frame.width, frame.height));
    }
    buffer.truncate(frame.buffer_size());
    let rgba = expand_to_rgba(frame.color_type, &buffer)?;
    Ok((frame.width, frame.height, rgba))
}

fn expand_to_rgba(color_type: png::ColorType, data: &[u8]) -> Result<Vec<u8>, String> {
    match color_type {
        png::ColorType::Grayscale => Ok(data.iter().flat_map(|&gray| [gray, gray, gray, 255]).collect()),
        png::ColorType::GrayscaleAlpha => Ok(data.chunks_exact(2).flat_map(|px| [px[0], px[0], px[0], px[1]]).collect()),
        png::ColorType::Rgb => Ok(data.chunks_exact(3).flat_map(|px| [px[0], px[1], px[2], 255]).collect()),
        png::ColorType::Rgba => Ok(data.to_vec()),
        png::ColorType::Indexed => Err("indexed color was not expanded".to_string()),
    }
}

/// Decodes a `.pat` or `.png` pattern to 8-bit luminance.
fn load_pattern(filename: &str, asset: Option<&AssetFile>) -> Result<PatternData, String> {
    let (name, bytes) = matching_asset(filename, asset)
        .ok_or_else(|| format!("pattern file {} is missing; texture not applied", base_name(filename)))?;
    decode_pattern_file(name, bytes)
}

/// Decodes a pattern file (`.pat` or `.png`) by its name to 8-bit luminance. Shared by the engine loader and the Studio preview.
pub fn decode_pattern_file(name: &str, bytes: &[u8]) -> Result<PatternData, String> {
    match extension(name).as_str() {
        "pat" => parse_pat(bytes).map(|(pattern, _)| pattern).map_err(|reason| pattern_unreadable(name, &reason)),
        "png" => {
            let (width, height, rgba) = decode_png_rgba(bytes).map_err(|reason| pattern_unreadable(name, &reason))?;
            Ok(PatternData::from_rgba(width, height, &rgba))
        }
        _ => Err(format!("pattern file {} is not supported (only .pat and .png)", base_name(name))),
    }
}

fn pattern_unreadable(name: &str, reason: &str) -> String {
    format!("pattern file {} could not be read ({reason})", base_name(name))
}

/// Last path component, accepting both `/` and `\` separators.
fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Texture
// ---------------------------------------------------------------------------

fn apply_texture(
    texture: Option<&Texture>,
    strength: Option<&CurveOption>,
    pattern: Option<&AssetFile>,
    erase: bool,
    ignored: &mut Vec<String>,
) -> Option<TextureConfig> {
    let texture = texture?;
    if !texture.enabled {
        ignored.push("texture is off in the preset; not applied".to_string());
        return None;
    }
    let Some(mode) = texture_blend_mode(texture.mode) else {
        ignored.push(format!("texture mode {} is not supported", texture.mode));
        return None;
    };
    match load_pattern(&texture.pattern_file, pattern) {
        Ok(pattern_data) => Some(texture_config(texture, mode, pattern_data, texture_strength(strength), erase)),
        Err(reason) => {
            ignored.push(reason);
            None
        }
    }
}

/// Krita `KisTextureMaskInfo::fillProperties`: `Invert` XOR `AutoInvertOnErase` while the brush erases.
/// Krita stores the cutoffs as 0..255, the engine keeps them as fractions of 1.
fn texture_config(texture: &Texture, mode: TextureBlendMode, pattern: PatternData, strength: f32, erase: bool) -> TextureConfig {
    TextureConfig {
        pattern: Arc::new(pattern),
        scale: positive_or(texture.scale, 1.0).max(0.01),
        offset_x: texture.offset_x,
        offset_y: texture.offset_y,
        random_offset_x: texture.random_offset_x,
        random_offset_y: texture.random_offset_y,
        brightness: finite_or(texture.brightness, 0.0).clamp(-1.0, 1.0),
        contrast: finite_or(texture.contrast, 1.0).clamp(0.0, 2.0),
        cutoff_left: (texture.cutoff_left / 255.0).clamp(0.0, 1.0),
        cutoff_right: (texture.cutoff_right / 255.0).clamp(0.0, 1.0),
        invert: texture.invert != (texture.auto_invert_on_erase && erase),
        neutral_point: finite_or(texture.neutral_point, 0.5).clamp(0.0, 1.0),
        cutoff_policy: TextureCutoffPolicy::from_krita(texture.cutoff_policy),
        use_soft_texturing: texture.use_soft_texturing,
        mode,
        strength,
    }
}

/// Texture strength is the option's base amount. Its curve multiplies it per dab (`build_dynamics`).
fn texture_strength(option: Option<&CurveOption>) -> f32 {
    option.map_or(1.0, |option| unit(option.strength, 1.0))
}

/// Krita `KisTextureOptionData::TexturingMode` (KisTextureOptionData.h:29-45) to engine modes.
/// Only modes the engine has are mapped: 0 MULTIPLY, 1 SUBTRACT, 4 DARKEN, 5 OVERLAY.
/// The rest (2 LIGHTNESS, 3 GRADIENT, 6..15 dodge, burn, hard mix, height) are reported as unsupported.
/// Formula parity with Krita's DARKEN and OVERLAY is not verified.
fn texture_blend_mode(mode: u8) -> Option<TextureBlendMode> {
    match mode {
        0 => Some(TextureBlendMode::Multiply),
        1 => Some(TextureBlendMode::Subtract),
        4 => Some(TextureBlendMode::Darken),
        5 => Some(TextureBlendMode::Overlay),
        _ => None,
    }
}

/// The edge profile the engine draws for a Krita `MaskGenerator` id. Unknown ids draw as a circle, as the loader does.
pub fn engine_auto_mask(mask_id: &str) -> AutoMaskShape {
    if mask_id == "gauss" {
        AutoMaskShape::Gauss
    } else {
        AutoMaskShape::Circle
    }
}

/// Krita auto-brush `MaskGenerator` ids the engine draws. Any other id (for example `soft`) is drawn as a circle.
pub const PAINTED_AUTO_MASK_IDS: [&str; 2] = ["default", "gauss"];

/// `MaskGenerator type` values the engine draws. The engine only draws circles, so a square (`rect`) is not painted.
pub const PAINTED_AUTO_SHAPE_TYPES: [&str; 1] = ["circle"];

/// True when the engine paints this Krita `TexturingMode`. Other modes load as unsupported and are not painted.
pub fn texture_mode_painted(mode: u8) -> bool {
    texture_blend_mode(mode).is_some()
}

// ---------------------------------------------------------------------------
// Dynamics
// ---------------------------------------------------------------------------

/// Builds one `PropertyDynamicsConfig` per checked curve option. Each scaling sensor contributes one
/// mapping with output `[0, 1]`, and each fuzzy sensor an additive mapping. The curve strength is the
/// property's constant, except for opacity, flow and texture strength, whose base value already
/// holds it (`apply_curve_strength`).
fn build_dynamics(settings: &KppSettings, image_tip: bool, ignored: &mut Vec<String>) -> (BrushDynamicsConfig, Vec<SensorCurve>) {
    let mut dynamics = BrushDynamicsConfig::default();
    let mut dynamics_curves = Vec::new();
    for kind in CURVE_KINDS {
        // Krita NotCheckable options (Opacity, Flow) apply their curve without a checkbox.
        let Some(option) = settings.option(kind).filter(|option| (option.checked || !kind.is_checkable()) && option.use_curve) else {
            continue;
        };
        let name = option_label(kind);
        if kind == OptionKind::Ratio && image_tip {
            // Krita scales image tips by ratio too (kis_qimage_pyramid.cpp:136, kis_dab_shape.h:37).
            // Not applied here yet: stretching image tips is not implemented.
            ignored.push("ratio curve is not applied on image tips yet (Krita applies it)".to_string());
            continue;
        }
        if let Some(property) = property_mut(&mut dynamics, kind) {
            *property = build_property(option, name, ignored);
            apply_curve_strength(kind, option.strength, property);
            dynamics_curves.extend(sensor_curves(option_label(kind), option));
        }
    }
    (dynamics, dynamics_curves)
}

/// The sensor curves of one option, with the same sensor and combine-mode filters as `build_property`.
fn sensor_curves(param: &'static str, option: &CurveOption) -> Vec<SensorCurve> {
    let Some(calculation_mode) = combine_mode(option.mode) else {
        return Vec::new();
    };
    option
        .sensors
        .iter()
        .filter_map(|sensor| {
            let sensor_type = engine_sensor(&sensor.id).ok()?;
            Some(SensorCurve { param, calculation_mode, sensor: sensor_type, points: sensor.curve.clone() })
        })
        .collect()
}

/// Sets the property's constant to the curve strength, as Krita does (KisCurveOption.cpp:156).
/// Opacity, flow and texture strength keep their strength as the base value, so it is skipped for them.
fn apply_curve_strength(kind: OptionKind, strength: f32, property: &mut PropertyDynamicsConfig) {
    if matches!(kind, OptionKind::Opacity | OptionKind::Flow | OptionKind::TextureStrength) {
        return;
    }
    property.constant = finite_or(strength, 1.0).max(0.0);
}

fn build_property(option: &CurveOption, name: &str, ignored: &mut Vec<String>) -> PropertyDynamicsConfig {
    let Some(calculation_mode) = combine_mode(option.mode) else {
        ignored.push(format!("{name} combine mode {} is not supported", option.mode));
        return PropertyDynamicsConfig::default();
    };
    let mut property = PropertyDynamicsConfig { mappings: Vec::new(), calculation_mode, ..Default::default() };
    for sensor in &option.sensors {
        match engine_sensor(&sensor.id) {
            Ok(sensor_type) => {
                if sensor_type == SensorType::StrokeDirection {
                    property.drawing_angle_offset_deg = finite_or(sensor.angle_offset_deg, 0.0);
                }
                property.mappings.push(SensorDynamicsMapping {
                sensor: sensor_type,
                curve: DynamicsCurve::from_lut(curve_lut(&sensor.curve)),
                min_output: 0.0,
                max_output: 1.0,
                enabled: true,
                });
            }
            Err(reason) => ignored.push(format!("{name}: {reason}")),
        }
    }
    property
}

/// Krita curve mode: 0 multiply, 1 add, 2 max, 3 min. Mode 4 (difference) has no engine equivalent.
fn combine_mode(mode: u8) -> Option<DynamicsCalculationMode> {
    match mode {
        0 => Some(DynamicsCalculationMode::Multiply),
        1 => Some(DynamicsCalculationMode::Add),
        2 => Some(DynamicsCalculationMode::Max),
        3 => Some(DynamicsCalculationMode::Min),
        _ => None,
    }
}

/// Krita sensor id to engine sensor. Fuzzy sensors draw from the seeded `FuzzyDab` (`brush/fuzzy.rs`).
fn engine_sensor(sensor_id: &str) -> Result<SensorType, String> {
    match sensor_id {
        "pressure" => Ok(SensorType::Pressure),
        "declination" => Ok(SensorType::TiltElevation),
        "ascension" => Ok(SensorType::TiltAzimuth),
        "xtilt" => Ok(SensorType::XTilt),
        "ytilt" => Ok(SensorType::YTilt),
        "speed" => Ok(SensorType::Velocity),
        "drawingangle" => Ok(SensorType::StrokeDirection),
        "distance" => Ok(SensorType::Distance),
        "fuzzy" => Ok(SensorType::Fuzzy),
        "fuzzystroke" => Ok(SensorType::FuzzyStroke),
        other => Err(format!("{other} sensor is not supported")),
    }
}

fn property_mut(dynamics: &mut BrushDynamicsConfig, kind: OptionKind) -> Option<&mut PropertyDynamicsConfig> {
    match kind {
        OptionKind::Size => Some(&mut dynamics.size),
        OptionKind::Opacity => Some(&mut dynamics.opacity),
        OptionKind::Flow => Some(&mut dynamics.flow),
        OptionKind::Rotation => Some(&mut dynamics.angle),
        OptionKind::Softness => Some(&mut dynamics.softness),
        OptionKind::Spacing => Some(&mut dynamics.spacing),
        OptionKind::Ratio => Some(&mut dynamics.ratio),
        OptionKind::TextureStrength => Some(&mut dynamics.texture_strength),
        OptionKind::Scatter => None,
    }
}

fn option_label(kind: OptionKind) -> &'static str {
    match kind {
        OptionKind::Size => "size",
        OptionKind::Opacity => "opacity",
        OptionKind::Flow => "flow",
        OptionKind::Rotation => "rotation",
        OptionKind::Scatter => "scatter",
        OptionKind::Softness => "softness",
        OptionKind::Spacing => "spacing",
        OptionKind::Ratio => "ratio",
        OptionKind::TextureStrength => "texture strength",
    }
}

/// Lists settings that are present but not applied by the engine.
fn note_unapplied(settings: &KppSettings, ignored: &mut Vec<String>) {
    if settings.airbrush {
        ignored.push("airbrush mode is not supported".to_string());
    }
}

/// Krita Scatter (KisScatterOption.cpp): the checkbox, strength, axes and sensor curves.
/// The strength stays apart from the curve, because Scatter clamps to [0, 5] rather than [0, 1].
fn build_scatter(settings: &KppSettings, ignored: &mut Vec<String>) -> ScatterConfig {
    let mut scatter = ScatterConfig { axis_x: settings.scatter_axis_x, axis_y: settings.scatter_axis_y, ..Default::default() };
    let Some(option) = settings.option(OptionKind::Scatter) else {
        return scatter;
    };
    scatter.enabled = option.checked;
    scatter.strength = finite_or(option.strength, 1.0).max(0.0);
    if option.use_curve {
        scatter.dynamics = build_property(option, "scatter", ignored);
    }
    scatter
}

// ---------------------------------------------------------------------------
// Curves
// ---------------------------------------------------------------------------

/// Builds the 256-entry LUT for a Krita curve, the same way the frontend does.
/// Points are sanitized, then a natural cubic spline is evaluated at `i / 255`.
/// This is `ui/engine/math/dynamics_curve.ts` (`evaluateNaturalSplineCurve`), so keep them in step.
pub fn curve_lut(points: &[CurvePoint]) -> [f32; 256] {
    let sanitized = sanitize_curve(points);
    let moments = spline_second_derivatives(&sanitized);
    let mut lut = [0.0; 256];
    for (index, entry) in lut.iter_mut().enumerate() {
        *entry = natural_spline_at(&sanitized, &moments, index as f32 / 255.0);
    }
    lut
}

/// Drops non-finite points, clamps to `[0, 1]`, sorts by x, merges points whose x differs by
/// less than `1e-4` (the later one wins). Adds no endpoints: the spline is held flat outside the
/// stored points, as Krita's KisCubicCurve does. Empty input is linear.
fn sanitize_curve(points: &[CurvePoint]) -> Vec<CurvePoint> {
    let mut sorted: Vec<CurvePoint> = points
        .iter()
        .filter(|point| point.input.is_finite() && point.output.is_finite())
        .map(|point| CurvePoint {
            input: point.input.clamp(0.0, 1.0),
            output: point.output.clamp(0.0, 1.0),
            is_corner: point.is_corner,
        })
        .collect();
    if sorted.is_empty() {
        return vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)];
    }
    sorted.sort_by(|a, b| a.input.total_cmp(&b.input));
    let mut merged: Vec<CurvePoint> = Vec::with_capacity(sorted.len() + 2);
    for point in sorted {
        match merged.last_mut() {
            Some(last) if (last.input - point.input).abs() < 1e-4 => *last = point,
            _ => merged.push(point),
        }
    }
    merged
}

/// Natural cubic spline value at `input` for sanitized points (at least one).
/// Outside the first/last point the first/last y is held flat.
/// `moments` are the second derivatives from `spline_second_derivatives`.
fn natural_spline_at(points: &[CurvePoint], moments: &[f32], input: f32) -> f32 {
    let x = input.clamp(0.0, 1.0);
    let first = points[0];
    let last = points[points.len() - 1];
    if x <= first.input {
        return first.output;
    }
    if x >= last.input {
        return last.output;
    }
    if points.len() == 1 {
        return first.output;
    }
    let interval = find_interval(points, x);
    let (left, right) = (points[interval], points[interval + 1]);
    let width = right.input - left.input;
    if width < 1e-6 {
        return left.output;
    }
    let t = (x - left.input) / width;
    let u = 1.0 - t;
    // Cubic Hermite-style spline form: linear blend plus the second-derivative correction terms.
    let value = u * left.output
        + t * right.output
        + (width * width / 6.0) * ((u * u * u - u) * moments[interval] + (t * t * t - t) * moments[interval + 1]);
    value.clamp(0.0, 1.0)
}

/// Index `k` of the segment `[points[k], points[k+1]]` that contains `x`, or 0 if none does.
fn find_interval(points: &[CurvePoint], x: f32) -> usize {
    (0..points.len() - 1).find(|&i| x >= points[i].input && x <= points[i + 1].input).unwrap_or(0)
}

/// Solves the tridiagonal system for the spline's second derivatives with the Thomas algorithm.
/// Segments narrower than `1e-6` and near-singular rows are skipped, as in the frontend.
/// A corner knot resets the forward sweep, which pins its second derivative to 0 on both sides
/// (Krita: C0 only at corners, so the slope may break there).
fn spline_second_derivatives(points: &[CurvePoint]) -> Vec<f32> {
    let n = points.len();
    let mut c_prime = vec![0.0f32; n];
    let mut d_prime = vec![0.0f32; n];
    for i in 1..n - 1 {
        if points[i].is_corner {
            continue;
        }
        let h_prev = points[i].input - points[i - 1].input;
        let h_curr = points[i + 1].input - points[i].input;
        if h_prev < 1e-6 || h_curr < 1e-6 {
            continue;
        }
        let delta_prev = (points[i].output - points[i - 1].output) / h_prev;
        let delta_curr = (points[i + 1].output - points[i].output) / h_curr;
        let rhs = 6.0 * (delta_curr - delta_prev);
        let denom = 2.0 * (h_prev + h_curr) - h_prev * c_prime[i - 1];
        if denom.abs() > 1e-6 {
            c_prime[i] = h_curr / denom;
            d_prime[i] = (rhs - h_prev * d_prime[i - 1]) / denom;
        }
    }
    let mut moments = vec![0.0f32; n];
    for i in (1..n - 1).rev() {
        moments[i] = d_prime[i] - c_prime[i] * moments[i + 1];
    }
    moments
}

// ---------------------------------------------------------------------------
// Value guards
// ---------------------------------------------------------------------------

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn positive_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 { value } else { fallback }
}

/// Finite value clamped to `[0, 1]`. NaN or infinite input gives `fallback`.
fn unit(value: f32, fallback: f32) -> f32 {
    finite_or(value, fallback).clamp(0.0, 1.0)
}

fn clamp_diameter(value: f32) -> f32 {
    finite_or(value, FALLBACK_DIAMETER).clamp(MIN_DIAMETER, MAX_DIAMETER)
}

fn clamp_spacing(value: f32) -> f32 {
    finite_or(value, FALLBACK_SPACING).clamp(MIN_SPACING, MAX_SPACING)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::canvas::CanvasView;
    use crate::brush::engine::PixelBrushEngine;
    use crate::brush::fuzzy::{FuzzyDab, FuzzyStream};
    use crate::brush::kpp::{CurvePoint, KppDocument, Sensor};
    use crate::stroke::StrokeEvent;

    const STUDIO_PEN: &[u8] = include_bytes!("../../../../../resources/presets/studio_pen.kpp");
    const TECHNICAL_PENCIL: &[u8] = include_bytes!("../../../../../resources/presets/technical_pencil.kpp");
    const CALLIGRAPHY_PEN: &[u8] = include_bytes!("../../../../../resources/presets/calligraphy_pen.kpp");
    const SOFT_AIRBRUSH: &[u8] = include_bytes!("../../../../../resources/presets/soft_airbrush.kpp");
    const SKETCH_2B_PENCIL: &[u8] = include_bytes!("../../fixtures/krita/sketch_v2_2b_pencil.kpp");
    const SKETCH_2B_SHADER: &[u8] = include_bytes!("../../fixtures/krita/sketch_v2_2b_shader.kpp");
    const SKETCH_GRAINY: &[u8] = include_bytes!("../../fixtures/krita/sketch_v2_sketch_grainy.kpp");
    /// Pressures the Krita Sketch_V2 pencils were checked at.
    const CHECK_PRESSURES: [f32; 5] = [0.1, 0.3, 0.5, 0.7, 1.0];

    fn preset(bytes: &[u8]) -> KppSettings {
        KppDocument::parse(bytes).unwrap().settings().unwrap()
    }

    fn load(settings: &KppSettings) -> LoadedBrush {
        load_brush(settings, &BrushConfig::default(), &BrushAssets::default())
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-4, "{actual} != {expected}");
    }

    fn plain_settings(paintop: &str, tip: Option<Tip>) -> KppSettings {
        KppSettings {
            name: "Test".into(),
            paintop_id: paintop.into(),
            tip,
            airbrush: false,
            erase: false,
            scatter_axis_x: true,
            scatter_axis_y: true,
            options: Vec::new(),
            texture: None,
            paint_op_action: None,
            laya_smoothing: None,
            laya_tags: None,
            precision_level: None,
            precision_auto: None,
        }
    }

    #[test]
    fn painting_mode_follows_krita_paint_op_action() {
        let mut settings = plain_settings("paintbrush", None);
        assert_eq!(painting_mode(&settings), PaintingMode::Buildup, "no stored action is build-up, as Krita reads it");
        settings.paint_op_action = Some(1);
        assert_eq!(painting_mode(&settings), PaintingMode::Buildup);
        settings.paint_op_action = Some(2);
        assert_eq!(painting_mode(&settings), PaintingMode::Wash);
        settings.paint_op_action = Some(0);
        assert_eq!(painting_mode(&settings), PaintingMode::Wash, "Krita treats every value other than 1 as wash");
    }

    fn auto_tip(diameter: f32, ratio: f32, hfade: f32, vfade: f32, spacing: f32, angle: f32) -> Tip {
        Tip { shape: TipShape::Auto { diameter, ratio, hfade, vfade, mask_id: "default".into(), shape_type: "circle".into(), antialias: true, spikes: 2.0 }, spacing, auto_spacing: false, angle, density: 1.0, randomness: 0.0 }
    }

    fn image_tip(filename: &str, scale: f32) -> Tip {
        Tip { shape: TipShape::Predefined { brush_type: "img".into(), filename: filename.into(), scale, image: Default::default() }, spacing: 0.1, auto_spacing: false, angle: 0.0, density: 1.0, randomness: 0.0 }
    }

    fn curve_option(checked: bool, use_curve: bool, strength: f32, mode: u8, sensors: Vec<Sensor>) -> CurveOption {
        CurveOption { checked, use_curve, strength, mode, sensors }
    }

    fn sensor(id: &str, curve: Vec<CurvePoint>) -> Sensor {
        Sensor { id: id.into(), curve, angle_offset_deg: 0.0 }
    }

    fn encode_png(width: u32, height: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
        out
    }

    fn asset(name: &str, bytes: Vec<u8>) -> Option<AssetFile> {
        Some((name.to_string(), bytes))
    }

    fn mask_of(config: &BrushConfig) -> &[u8] {
        match &config.tip_type {
            BrushTipType::Predefined { tip_data, .. } => &tip_data.mask,
            other => panic!("expected image tip, got {other:?}"),
        }
    }

    fn pressure_event(pressure: f32) -> StrokeEvent {
        StrokeEvent::new(0.0, 0.0, pressure, 0.0)
    }

    /// Number of canvas pixels changed by one dab from `config`, on a white 64x64 canvas.
    fn dab_pixel_count(config: BrushConfig) -> usize {
        let mut engine = PixelBrushEngine::new(config);
        let mut canvas = CanvasView::with_color(64, 64, [255, 255, 255, 255]);
        engine.paint_dab_at(StrokeEvent::new(32.0, 32.0, 1.0, 0.0), &mut canvas);
        canvas.as_slice().chunks_exact(4).filter(|px| px[..3] != [255, 255, 255]).count()
    }

    #[test]
    fn bundled_presets_load_with_expected_values() {
        let studio = load(&preset(STUDIO_PEN));
        assert!(studio.engine_supported);
        assert_close(studio.config.diameter, 24.0);
        assert_close(studio.config.softness, 0.15);
        assert_close(studio.config.spacing, 0.12);
        assert!(!studio.config.size_by_pressure, "size curve replaces the pressure flag");
        assert!(studio.config.dynamics.size.is_active());
        assert!(studio.ignored.is_empty(), "{:?}", studio.ignored);

        let pencil = load(&preset(TECHNICAL_PENCIL));
        assert_close(pencil.config.diameter, 8.0);
        assert_close(pencil.config.opacity, 0.85);
        assert_close(pencil.config.flow, 0.9);
        assert!(pencil.config.dynamics.opacity.is_active());

        let airbrush = load(&preset(SOFT_AIRBRUSH));
        assert_close(airbrush.config.diameter, 64.0);
        assert_close(airbrush.config.softness, 0.85);
        assert!(airbrush.ignored.iter().any(|line| line.contains("airbrush")), "{:?}", airbrush.ignored);
    }

    #[test]
    fn calligraphy_tip_is_elliptical_and_rotated() {
        let loaded = load(&preset(CALLIGRAPHY_PEN));
        match loaded.config.tip_type {
            BrushTipType::Auto { aspect_ratio, angle_radians } => {
                assert_close(aspect_ratio, 0.6);
                assert_close(angle_radians, 0.785);
            }
            other => panic!("expected auto tip, got {other:?}"),
        }
        assert_close(loaded.config.diameter, 28.0);
        assert_close(loaded.config.softness, 0.1);
    }

    #[test]
    fn calligraphy_dab_is_visibly_not_round() {
        let loaded = load(&preset(CALLIGRAPHY_PEN));
        let round = BrushConfig {
            tip_type: BrushTipType::Auto { aspect_ratio: 1.0, angle_radians: 0.0 },
            ..loaded.config.clone()
        };
        let elliptical_pixels = dab_pixel_count(loaded.config);
        let round_pixels = dab_pixel_count(round);
        assert!(elliptical_pixels > 0);
        // Ellipse area is `ratio` times a circle of the same diameter, so 0.6 of the round dab.
        assert!((elliptical_pixels as f32) < 0.8 * round_pixels as f32, "{elliptical_pixels} vs {round_pixels}");
    }

    #[test]
    fn png_rgb_black_shape_on_white_paints_the_shape() {
        let mut data = vec![255u8; 4 * 4 * 3];
        for y in 1..3 {
            for x in 1..3 {
                let idx = (y * 4 + x) * 3;
                data[idx..idx + 3].fill(0);
            }
        }
        let bytes = encode_png(4, 4, png::ColorType::Rgb, &data);
        let assets = BrushAssets { tip: asset("shape.png", bytes), pattern: None };
        let loaded = load_brush(&plain_settings("paintbrush", Some(image_tip("shape.png", 1.0))), &BrushConfig::default(), &assets);
        assert!(loaded.ignored.is_empty(), "{:?}", loaded.ignored);
        assert_close(loaded.config.diameter, 4.0);
        let mask = mask_of(&loaded.config);
        assert_eq!(mask[0], 0, "white paper is transparent");
        assert_eq!(mask[5], 255, "black ink is opaque");
    }

    #[test]
    fn png_rgba_uses_alpha_as_coverage() {
        let mut data = vec![0u8; 2 * 2 * 4];
        data[0..4].copy_from_slice(&[0, 0, 0, 255]);
        let bytes = encode_png(2, 2, png::ColorType::Rgba, &data);
        let mask = decode_tip_mask(bytes, "dot.png");
        assert_eq!(mask, vec![255, 0, 0, 0]);
    }

    #[test]
    fn png_gray_and_gray_alpha_tips_decode() {
        let gray = encode_png(2, 2, png::ColorType::Grayscale, &[255, 0, 255, 255]);
        assert_eq!(decode_tip_mask(gray, "gray.png"), vec![0, 255, 0, 0]);
        let gray_alpha = encode_png(2, 2, png::ColorType::GrayscaleAlpha, &[0, 255, 0, 0, 0, 0, 0, 0]);
        assert_eq!(decode_tip_mask(gray_alpha, "ga.png"), vec![255, 0, 0, 0]);
    }

    fn decode_tip_mask(bytes: Vec<u8>, name: &str) -> Vec<u8> {
        let assets = BrushAssets { tip: asset(name, bytes), pattern: None };
        let loaded = load_brush(&plain_settings("paintbrush", Some(image_tip(name, 1.0))), &BrushConfig::default(), &assets);
        assert!(loaded.ignored.is_empty(), "{:?}", loaded.ignored);
        mask_of(&loaded.config).to_vec()
    }

    #[test]
    fn image_tip_scale_is_applied_once() {
        let bytes = encode_png(8, 8, png::ColorType::Rgba, &[255u8; 8 * 8 * 4]);
        let assets = BrushAssets { tip: asset("dot.png", bytes), pattern: None };
        let loaded = load_brush(&plain_settings("paintbrush", Some(image_tip("dot.png", 0.5))), &BrushConfig::default(), &assets);
        assert_close(loaded.config.diameter, 4.0);
        match loaded.config.tip_type {
            BrushTipType::Predefined { scale, .. } => assert_close(scale, 1.0),
            other => panic!("expected image tip, got {other:?}"),
        }
    }

    #[test]
    fn missing_tip_asset_falls_back_to_round_with_reason() {
        let settings = plain_settings("paintbrush", Some(image_tip("gone.gbr", 1.0)));
        let loaded = load(&settings);
        assert_close(loaded.config.diameter, FALLBACK_DIAMETER);
        assert_eq!(loaded.config.tip_type, BrushTipType::Auto { aspect_ratio: 1.0, angle_radians: 0.0 });
        assert_eq!(loaded.ignored.len(), 1);
        assert!(loaded.ignored[0].contains("missing"));
    }

    #[test]
    fn tip_asset_with_other_name_counts_as_missing() {
        let bytes = encode_png(2, 2, png::ColorType::Rgb, &[0u8; 12]);
        let assets = BrushAssets { tip: asset("other.png", bytes), pattern: None };
        let loaded = load_brush(&plain_settings("paintbrush", Some(image_tip("tip.png", 1.0))), &BrushConfig::default(), &assets);
        assert!(loaded.ignored[0].contains("missing"), "{:?}", loaded.ignored);
    }

    #[test]
    fn unsupported_and_corrupt_tip_files_fall_back_to_round() {
        let cases = [("brush.gih", vec![1u8, 2, 3], "not supported"), ("bad.png", vec![1u8, 2, 3], "could not be read")];
        for (name, bytes, expected) in cases {
            let assets = BrushAssets { tip: asset(name, bytes), pattern: None };
            let loaded = load_brush(&plain_settings("paintbrush", Some(image_tip(name, 1.0))), &BrushConfig::default(), &assets);
            assert_close(loaded.config.diameter, FALLBACK_DIAMETER);
            assert!(loaded.ignored[0].contains(expected), "{name}: {:?}", loaded.ignored);
        }
    }

    const SK2_01_PRESET: &str = "../../../test-brushes/_sweep/bundles/Sketch_V2/paintoppresets/c) SK2-01 2B Details.kpp";
    const SK2_01_TIP: &str = "../../../test-brushes/_sweep/bundles/Sketch_V2/brushes/circle_hard_eroded.gih";

    fn gih_bytes(header: &str, cell_width: u32) -> Vec<u8> {
        let mut bytes = format!("Name\n{header}\n").into_bytes();
        bytes.extend_from_slice(&28u32.to_be_bytes());
        bytes.extend_from_slice(&2u32.to_be_bytes());
        bytes.extend_from_slice(&cell_width.to_be_bytes());
        bytes
    }

    #[test]
    fn gih_tip_falls_back_to_round_at_krita_size() {
        // Krita size = scale * cellwidth = 0.0585938 * 256 = 15.
        let assets = BrushAssets { tip: asset("cells.gih", gih_bytes("3 ncells:3 cellwidth:256", 256)), pattern: None };
        let loaded = load_brush(&plain_settings("paintbrush", Some(image_tip("cells.gih", 0.0585938))), &BrushConfig::default(), &assets);
        assert_close(loaded.config.diameter, 15.0);
        assert_eq!(loaded.config.tip_type, BrushTipType::Auto { aspect_ratio: 1.0, angle_radians: 0.0 });
        assert!(loaded.ignored[0].contains("not supported"), "{:?}", loaded.ignored);
    }

    #[test]
    fn corrupt_gih_tip_keeps_the_default_round_size() {
        let assets = BrushAssets { tip: asset("cells.gih", vec![1, 2, 3]), pattern: None };
        let loaded = load_brush(&plain_settings("paintbrush", Some(image_tip("cells.gih", 0.0585938))), &BrushConfig::default(), &assets);
        assert_close(loaded.config.diameter, FALLBACK_DIAMETER);
    }

    #[test]
    fn real_sk2_01_gih_tip_loads_as_round_at_15_px() {
        let (Ok(preset), Ok(tip)) = (std::fs::read(SK2_01_PRESET), std::fs::read(SK2_01_TIP)) else {
            return; // the test-brushes bundle is optional
        };
        let settings = crate::brush::kpp::KppDocument::parse(&preset).unwrap().settings().unwrap();
        let assets = BrushAssets { tip: asset("circle_hard_eroded.gih", tip), pattern: None };
        let loaded = load_brush(&settings, &BrushConfig::default(), &assets);
        assert_close(loaded.config.diameter, 15.0);
    }

    #[test]
    fn use_auto_spacing_comes_from_the_tip_and_is_reset_on_the_next_load() {
        // `spacing` holds autoSpacingCoeff when useAutoSpacing is set; the engine must know to use the Krita step.
        let mut auto = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.8, 0.0)));
        auto.tip.as_mut().unwrap().auto_spacing = true;
        let config = load(&auto).config;
        assert!(config.auto_spacing);
        assert_close(config.spacing, 0.8);
        let fixed = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.2, 0.0)));
        let stale = BrushConfig { auto_spacing: true, ..BrushConfig::default() };
        let loaded = load_brush(&fixed, &stale, &BrushAssets::default()).config;
        assert!(!loaded.auto_spacing, "a fixed-spacing preset loaded after an auto one must not keep the auto step");
    }

    #[test]
    fn size_curve_maps_pressure_through_the_spline() {
        let mut settings = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        settings.options = vec![(OptionKind::Size, curve_option(true, true, 1.0, 0, vec![sensor("pressure", vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 0.5)])]))];
        let config = load(&settings).config;
        assert!(!config.size_by_pressure);
        let fuzzy = FuzzyDab::new(0, 0);
        assert_close(config.dynamics.size.evaluate(&pressure_event(1.0), 0.0, 0.0, 0.0, 0.0, fuzzy, FuzzyStream::Size), 0.5);
        assert_close(config.dynamics.size.evaluate(&pressure_event(0.0), 0.0, 0.0, 0.0, 0.0, fuzzy, FuzzyStream::Size), 0.0);
    }

    #[test]
    fn curve_lut_handles_empty_out_of_range_and_nan_points() {
        let linear = curve_lut(&[]);
        assert_close(linear[0], 0.0);
        assert_close(linear[255], 1.0);
        assert_close(linear[128], 128.0 / 255.0);
        let clamped = curve_lut(&[CurvePoint::new(f32::NAN, 0.3), CurvePoint::new(0.5, 2.0), CurvePoint::new(-1.0, -4.0)]);
        assert_close(clamped[0], 0.0);
        assert_close(clamped[255], 1.0);
        assert!(clamped.iter().all(|value| (0.0..=1.0).contains(value)));
    }

    /// Curve from `SK2-07 Ghost Lines.kpp`: Krita holds y=0.24623 flat for x >= 0.44497.
    const GHOST_LINES_CURVE: [CurvePoint; 3] = [CurvePoint::new(0.0, 0.0), CurvePoint::new(0.161764, 0.819096), CurvePoint::new(0.44497, 0.24623)];

    #[test]
    fn curve_lut_holds_first_and_last_point_flat_without_endpoints() {
        let lut = curve_lut(&GHOST_LINES_CURVE);
        assert_close(lut[(0.55f32 * 255.0).round() as usize], 0.24623);
        assert_close(lut[(0.7f32 * 255.0).round() as usize], 0.24623);
        assert_close(lut[255], 0.24623);
        let peak = lut.iter().cloned().fold(0.0f32, f32::max);
        assert!((0.82..=0.95).contains(&peak), "peak {peak}");
    }

    #[test]
    fn curve_lut_holds_a_first_point_right_of_zero_flat() {
        let lut = curve_lut(&[CurvePoint::new(0.2, 0.5), CurvePoint::new(0.8, 0.9)]);
        assert_close(lut[0], 0.5);
        assert_close(lut[51], 0.5);
        assert_close(lut[255], 0.9);
        assert_close(lut[128], 0.5 + (128.0 / 255.0 - 0.2) / 0.6 * 0.4);
    }

    #[test]
    fn curve_lut_single_point_is_constant() {
        let lut = curve_lut(&[CurvePoint::new(0.3, 0.6)]);
        assert!(lut.iter().all(|value| (value - 0.6).abs() < 1e-6));
    }

    /// Corner curve shared with `dynamics_curve.test.ts`: knot at x=0.5 is a corner, so the spline
    /// is not C2 there. Expected values come from the same algorithm, evaluated at `i / 255`.
    const CORNER_CURVE: [CurvePoint; 5] = [
        CurvePoint::new(0.0, 0.0),
        CurvePoint::new(0.25, 0.6),
        CurvePoint::corner(0.5, 0.2),
        CurvePoint::new(0.75, 0.9),
        CurvePoint::new(1.0, 1.0),
    ];

    #[test]
    fn curve_lut_corner_knot_breaks_the_slope_and_matches_the_frontend() {
        let lut = curve_lut(&CORNER_CURVE);
        assert_close(lut[32], 0.395048);
        assert_close(lut[96], 0.491016);
        assert_close(lut[128], 0.206667);
        assert_close(lut[160], 0.613459);
        assert_close(lut[191], 0.898424);
        assert_close(lut[255], 1.0);
    }

    #[test]
    fn curve_lut_corner_flag_changes_only_the_segments_next_to_it() {
        let smooth: Vec<CurvePoint> = CORNER_CURVE.iter().map(|point| CurvePoint::new(point.input, point.output)).collect();
        let corner_lut = curve_lut(&CORNER_CURVE);
        let smooth_lut = curve_lut(&smooth);
        assert_close(smooth_lut[96], 0.36971);
        assert!((corner_lut[96] - smooth_lut[96]).abs() > 0.1);
        assert_close(smooth_lut[191], 0.897579);
    }

    #[test]
    fn unsupported_engine_keeps_base_and_reports_once() {
        let mut base = BrushConfig::default();
        base.diameter = 33.0;
        let loaded = load_brush(&plain_settings("colorsmudge", None), &base, &BrushAssets::default());
        assert!(!loaded.engine_supported);
        assert_eq!(loaded.paintop_id, "colorsmudge");
        assert_eq!(loaded.config, base);
        assert_eq!(loaded.ignored.len(), 1);
    }

    #[test]
    fn unequal_fades_report_and_use_horizontal() {
        let loaded = load(&plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 0.5, 0.8, 0.1, 0.0))));
        assert_close(loaded.config.softness, 0.5);
        assert!(loaded.ignored.iter().any(|line| line.contains("vertical")));
    }

    #[test]
    fn degenerate_auto_values_are_clamped_or_defaulted() {
        let nan = load(&plain_settings("paintbrush", Some(auto_tip(f32::NAN, 0.0, f32::NAN, f32::NAN, -1.0, f32::NAN))));
        assert_close(nan.config.diameter, FALLBACK_DIAMETER);
        assert_close(nan.config.softness, 0.0);
        assert_close(nan.config.spacing, MIN_SPACING);
        assert_eq!(nan.config.tip_type, BrushTipType::Auto { aspect_ratio: 0.01, angle_radians: 0.0 });

        let negative = load(&plain_settings("paintbrush", Some(auto_tip(-5.0, 2.0, 2.0, 2.0, 50.0, 0.0))));
        assert_close(negative.config.diameter, MIN_DIAMETER);
        assert_close(negative.config.softness, 0.0);
        assert_close(negative.config.spacing, MAX_SPACING);

        let huge = load(&plain_settings("paintbrush", Some(auto_tip(1e9, 1.0, -3.0, -3.0, 0.1, 0.0))));
        assert_close(huge.config.diameter, MAX_DIAMETER);
        assert_close(huge.config.softness, 1.0);
    }

    #[test]
    fn opacity_and_flow_strength_are_clamped() {
        let mut settings = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        settings.options = vec![
            (OptionKind::Opacity, curve_option(false, false, 1.5, 0, Vec::new())),
            (OptionKind::Flow, curve_option(false, false, f32::NAN, 0, Vec::new())),
        ];
        let config = load(&settings).config;
        assert_close(config.opacity, 1.0);
        assert_close(config.flow, 1.0);
        settings.options = vec![(OptionKind::Opacity, curve_option(false, false, -0.5, 0, Vec::new()))];
        assert_close(load(&settings).config.opacity, 0.0);
    }

    #[test]
    fn gauss_mask_id_and_antialias_come_from_the_preset() {
        let tip = Tip {
            shape: TipShape::Auto { diameter: 12.0, ratio: 1.0, hfade: 0.5, vfade: 0.5, mask_id: "gauss".into(), shape_type: "circle".into(), antialias: false, spikes: 2.0 },
            spacing: 0.1,
            auto_spacing: false, angle: 0.0, density: 1.0, randomness: 0.0,
        };
        let loaded = load_brush(&plain_settings("paintbrush", Some(tip)), &BrushConfig::default(), &BrushAssets::default());
        assert_eq!(loaded.config.auto_mask, AutoMaskShape::Gauss);
        assert!(!loaded.config.antialias);
        assert!(loaded.ignored.is_empty());
    }

    #[test]
    fn unsupported_mask_id_is_drawn_as_circle_and_reported() {
        let tip = Tip {
            shape: TipShape::Auto { diameter: 12.0, ratio: 1.0, hfade: 1.0, vfade: 1.0, mask_id: "soft".into(), shape_type: "circle".into(), antialias: true, spikes: 2.0 },
            spacing: 0.1,
            auto_spacing: false, angle: 0.0, density: 1.0, randomness: 0.0,
        };
        let loaded = load_brush(&plain_settings("paintbrush", Some(tip)), &BrushConfig::default(), &BrushAssets::default());
        assert_eq!(loaded.config.auto_mask, AutoMaskShape::Circle);
        assert!(loaded.ignored.iter().any(|reason| reason.contains("\"soft\"")), "{:?}", loaded.ignored);
    }

    #[test]
    fn erase_composite_op_sets_erase_blend_and_normal_stays_normal() {
        let mut eraser = plain_settings("paintbrush", Some(auto_tip(12.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        eraser.erase = true;
        assert_eq!(load(&eraser).config.blend_mode, ColorBlendMode::Erase);
        let ink = plain_settings("paintbrush", Some(auto_tip(12.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        assert_eq!(load(&ink).config.blend_mode, ColorBlendMode::Normal);
    }

    #[test]
    fn base_preset_fields_do_not_leak_into_loaded_brush() {
        let mut base = BrushConfig::default();
        base.color = [1, 2, 3, 4];
        base.is_erase = true;
        base.antialias = false;
        base.size_by_pressure = true;
        base.opacity_by_pressure = true;
        base.texture_by_pressure = true;
        base.blend_mode = ColorBlendMode::Multiply;
        base.pressure_lut = Some(Box::new([0.5; 256]));
        base.texture = Some(TextureConfig {
            pattern: Arc::new(PatternData::from_grayscale(1, 1, vec![0])),
            scale: 1.0, offset_x: 0, offset_y: 0, brightness: 0.0, contrast: 1.0,
            mode: TextureBlendMode::Multiply, strength: 1.0, ..TextureConfig::default()
        });
        base.dynamics.size.mappings.push(SensorDynamicsMapping::new(SensorType::Pressure, 0.0, 1.0));
        let loaded = load_brush(&plain_settings("paintbrush", Some(auto_tip(12.0, 1.0, 1.0, 1.0, 0.1, 0.0))), &base, &BrushAssets::default());
        let config = loaded.config;
        assert_eq!(config.color, [1, 2, 3, 4]);
        assert!(config.is_erase);
        assert!(config.antialias, "antialiasEdges from the preset wins over the base config");
        assert!(!config.size_by_pressure && !config.opacity_by_pressure && !config.texture_by_pressure);
        assert_eq!(config.blend_mode, ColorBlendMode::Normal);
        assert!(config.texture.is_none());
        assert!(!config.dynamics.size.is_active());
        assert!(config.pressure_lut.is_none());
        assert_close(config.diameter, 12.0);
    }

    #[test]
    fn only_the_engine_modes_count_as_painted() {
        let painted: Vec<u8> = (0..=15).filter(|&mode| texture_mode_painted(mode)).collect();
        assert_eq!(painted, vec![0, 1, 4, 5]);
        assert!(!texture_mode_painted(16), "modes past Krita's list are not painted");
    }

    fn textured_settings(pattern_file: &str, mode: u8) -> KppSettings {
        let mut settings = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        settings.texture = Some(Texture {
            enabled: true,
            pattern_file: pattern_file.into(),
            scale: 2.0,
            brightness: 0.1,
            contrast: 1.0,
            invert: false,
            mode,
            offset_x: 0,
            offset_y: 0,
            random_offset_x: false,
            random_offset_y: false,
            neutral_point: 0.5,
            cutoff_left: 0.0,
            cutoff_right: 255.0,
            cutoff_policy: 0,
            use_soft_texturing: false,
            auto_invert_on_erase: false,
            pattern_md5: None,
        });
        settings
    }

    #[test]
    fn texture_applies_when_pattern_decodes() {
        let pattern = encode_png(2, 2, png::ColorType::Grayscale, &[0, 255, 255, 0]);
        let assets = BrushAssets { tip: None, pattern: asset("grain.png", pattern) };
        let loaded = load_brush(&textured_settings("grain.png", 0), &BrushConfig::default(), &assets);
        assert!(loaded.ignored.is_empty(), "{:?}", loaded.ignored);
        let texture = loaded.config.texture.expect("texture applied");
        assert_eq!((texture.pattern.width, texture.pattern.height), (2, 2));
        assert_close(texture.scale, 2.0);
        assert_close(texture.strength, 1.0);
        assert_eq!(texture.mode, TextureBlendMode::Multiply);
    }

    #[test]
    fn texture_missing_or_unsupported_is_reported() {
        let missing = load(&textured_settings("grain.png", 0));
        assert!(missing.config.texture.is_none());
        assert!(missing.ignored.iter().any(|line| line.contains("grain.png") && line.contains("missing")), "{:?}", missing.ignored);

        let pattern = encode_png(2, 2, png::ColorType::Grayscale, &[0, 255, 255, 0]);
        let assets = BrushAssets { tip: None, pattern: asset("grain.png", pattern) };
        let bad_mode = load_brush(&textured_settings("grain.png", 9), &BrushConfig::default(), &assets);
        assert!(bad_mode.config.texture.is_none());
        assert!(bad_mode.ignored.iter().any(|line| line.contains("mode 9")), "{:?}", bad_mode.ignored);
    }

    #[test]
    fn disabled_texture_is_reported() {
        let mut settings = textured_settings("grain.png", 0);
        settings.texture.as_mut().unwrap().enabled = false;
        let loaded = load(&settings);
        assert!(loaded.config.texture.is_none());
        assert!(loaded.ignored.iter().any(|line| line.contains("off")));
    }

    #[test]
    fn unsupported_sensors_and_combine_mode_are_reported() {
        let mut settings = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        settings.options = vec![
            (OptionKind::Size, curve_option(true, true, 1.0, 4, vec![sensor("pressure", Vec::new())])),
            (OptionKind::Rotation, curve_option(true, true, 1.0, 0, vec![sensor("perspective", Vec::new()), sensor("fuzzy", Vec::new())])),
        ];
        let loaded = load(&settings);
        assert!(!loaded.config.dynamics.size.is_active());
        // The perspective sensor is refused, the fuzzy sensor is kept, so the rotation is active with one mapping.
        assert_eq!(loaded.config.dynamics.angle.mappings.len(), 1);
        assert!(loaded.ignored.iter().any(|line| line.contains("combine mode 4")), "{:?}", loaded.ignored);
        assert!(loaded.ignored.iter().any(|line| line.contains("perspective")), "{:?}", loaded.ignored);
        assert!(!loaded.ignored.iter().any(|line| line.contains("fuzzy")), "{:?}", loaded.ignored);
    }

    #[test]
    fn ratio_curve_is_ignored_on_image_tip() {
        let pattern = encode_png(2, 2, png::ColorType::Rgb, &[0u8; 12]);
        let assets = BrushAssets { tip: asset("chalk.png", pattern), pattern: None };
        let mut settings = plain_settings("paintbrush", Some(image_tip("chalk.png", 1.0)));
        settings.options = vec![(OptionKind::Ratio, curve_option(true, true, 1.0, 0, vec![sensor("pressure", Vec::new())]))];
        let loaded = load_brush(&settings, &BrushConfig::default(), &assets);
        assert!(!loaded.config.dynamics.ratio.is_active());
        assert!(loaded.ignored.iter().any(|line| line.contains("ratio")), "{:?}", loaded.ignored);
    }

    #[test]
    fn checked_curves_are_kept_for_the_studio_with_every_sensor() {
        let mut settings = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        let curve = vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)];
        settings.options = vec![
            (OptionKind::Size, curve_option(true, true, 1.0, 1, vec![sensor("pressure", curve.clone()), sensor("speed", Vec::new())])),
            (OptionKind::Flow, curve_option(false, true, 1.0, 0, vec![sensor("pressure", curve.clone())])),
            (OptionKind::Softness, curve_option(true, true, 1.0, 0, vec![sensor("unknownsensor", curve.clone())])),
        ];
        let loaded = load(&settings);
        let size: Vec<_> = loaded.dynamics_curves.iter().filter(|c| c.param == "size").collect();
        assert_eq!(size.len(), 2, "{:?}", loaded.dynamics_curves);
        assert_eq!(size[0].sensor, SensorType::Pressure);
        assert_eq!(size[0].calculation_mode, DynamicsCalculationMode::Add);
        assert_eq!(size[0].points, curve);
        assert_eq!(size[1].sensor, SensorType::Velocity);
        assert!(size[1].points.is_empty(), "an empty curve stays linear");
        // Flow is not checkable in Krita, so its curve applies even unchecked. The unknown sensor is dropped.
        assert!(loaded.dynamics_curves.iter().any(|c| c.param == "flow" && c.sensor == SensorType::Pressure));
        assert!(loaded.dynamics_curves.iter().all(|c| c.param != "softness"));
    }

    #[test]
    fn checked_scatter_is_applied_and_not_reported() {
        let mut settings = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        settings.options = vec![
            (OptionKind::Scatter, curve_option(true, false, 0.4, 0, Vec::new())),
            (OptionKind::Size, curve_option(true, true, 0.5, 0, vec![sensor("pressure", Vec::new())])),
        ];
        let loaded = load(&settings);
        assert!(!loaded.ignored.iter().any(|line| line.contains("scatter")), "{:?}", loaded.ignored);
        assert!(loaded.config.scatter.enabled);
        assert_close(loaded.config.scatter.strength, 0.4);
        assert!(!loaded.ignored.iter().any(|line| line.contains("size curve strength")), "{:?}", loaded.ignored);
    }

    #[test]
    fn unchecked_scatter_is_loaded_off_with_its_strength() {
        let mut settings = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        settings.options = vec![(OptionKind::Scatter, curve_option(false, false, 2.0, 0, Vec::new()))];
        let scatter = load(&settings).config.scatter;
        assert!(!scatter.enabled);
        assert_close(scatter.strength, 2.0);
    }

    #[test]
    fn scatter_axes_come_from_the_preset_and_curve_is_loaded() {
        let mut settings = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        settings.scatter_axis_x = false;
        settings.options = vec![(OptionKind::Scatter, curve_option(true, true, 1.0, 0, vec![sensor("pressure", vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)])]))];
        let scatter = load(&settings).config.scatter;
        assert!(!scatter.axis_x && scatter.axis_y);
        assert!(scatter.dynamics.is_active());
    }

    #[test]
    fn checked_scatter_with_zero_strength_is_not_reported() {
        // Krita scatter jitter is diameter * strength, so 0 scatters nothing (KisScatterOption.cpp:34-40).
        let mut settings = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        settings.options = vec![(OptionKind::Scatter, curve_option(true, false, 0.0, 0, Vec::new()))];
        let loaded = load(&settings);
        assert!(!loaded.ignored.iter().any(|line| line.contains("scatter")), "{:?}", loaded.ignored);
    }

    #[test]
    fn size_curve_strength_is_the_property_constant() {
        // Krita: strength multiplies the whole sensor result (KisCurveOption.cpp:156), so the mapping stays [0, 1].
        let mut ignored = Vec::new();
        let settings = settings_with(vec![(OptionKind::Size, curve_option(true, true, 0.5, 0, vec![sensor("pressure", Vec::new())]))]);
        let (dynamics, _) = build_dynamics(&settings, false, &mut ignored);
        let mapping = &dynamics.size.mappings[0];
        assert_close(mapping.min_output, 0.0);
        assert_close(mapping.max_output, 1.0);
        assert_close(dynamics.size.constant, 0.5);
        assert!(ignored.is_empty(), "{ignored:?}");
    }

    #[test]
    fn multiply_strength_is_applied_once_across_sensors() {
        // Krita: strength * (p1 * p2). The constant is applied once, every mapping stays [0, 1].
        let mut ignored = Vec::new();
        let sensors = vec![sensor("pressure", Vec::new()), sensor("speed", Vec::new())];
        let settings = settings_with(vec![(OptionKind::Size, curve_option(true, true, 0.5, 0, sensors))]);
        let (dynamics, _) = build_dynamics(&settings, false, &mut ignored);
        assert_close(dynamics.size.constant, 0.5);
        assert_close(dynamics.size.mappings[0].max_output, 1.0);
        assert_close(dynamics.size.mappings[1].max_output, 1.0);
    }

    #[test]
    fn drawing_angle_rotation_keeps_the_file_angle_offset() {
        // The flat ColPen preset: Rotation = drawingangle with angleOffset="90", strength 1.
        let mut ignored = Vec::new();
        let mut drawing = sensor("drawingangle", Vec::new());
        drawing.angle_offset_deg = 90.0;
        let settings = settings_with(vec![(OptionKind::Rotation, curve_option(true, true, 1.0, 0, vec![drawing]))]);
        let (dynamics, _) = build_dynamics(&settings, false, &mut ignored);
        assert_eq!(dynamics.angle.mappings[0].sensor, SensorType::StrokeDirection);
        assert_eq!(dynamics.angle.drawing_angle_offset_deg, 90.0);
        assert!(ignored.is_empty(), "{ignored:?}");
    }

    #[test]
    fn rotation_strength_maps_sensor_to_half_turn_span() {
        // Krita: angle in half turns = 1 - s * (1 - 2c). In turns that is (1 - s) / 2 + s * c.
        // With s = 0.19 the turns for c = 0 and c = 1 are 0.405 and 0.595.
        let mut ignored = Vec::new();
        let settings = settings_with(vec![(OptionKind::Rotation, curve_option(true, true, 0.19, 0, vec![sensor("pressure", Vec::new())]))]);
        let (dynamics, _) = build_dynamics(&settings, false, &mut ignored);
        let fuzzy = FuzzyDab::new(0, 0);
        let turns = |pressure: f32| dynamics.angle.evaluate_rotation_turns(&pressure_event(pressure), 0.0, 0.0, 0.0, 0.0, fuzzy, FuzzyStream::Rotation);
        assert_close(turns(0.0), 0.405);
        assert_close(turns(1.0), 0.595);
        assert!(ignored.is_empty(), "{ignored:?}");
    }

    #[test]
    fn rotation_unit_at_full_strength_is_one_turn_per_sensor_range() {
        // At strength 1 Krita gives angle = 2c half turns = c turns, so the mapping stays [0, 1].
        let mut ignored = Vec::new();
        let settings = settings_with(vec![(OptionKind::Rotation, curve_option(true, true, 1.0, 0, vec![sensor("pressure", Vec::new())]))]);
        let (dynamics, _) = build_dynamics(&settings, false, &mut ignored);
        assert_close(dynamics.angle.mappings[0].min_output, 0.0);
        assert_close(dynamics.angle.mappings[0].max_output, 1.0);
    }

    #[test]
    fn rotation_strength_with_two_sensors_is_applied_as_constant() {
        // Krita combines the sensors first, then multiplies by the strength (KisCurveOption.cpp:70).
        let mut ignored = Vec::new();
        let sensors = vec![sensor("pressure", Vec::new()), sensor("speed", Vec::new())];
        let settings = settings_with(vec![(OptionKind::Rotation, curve_option(true, true, 0.5, 0, sensors))]);
        let (dynamics, _) = build_dynamics(&settings, false, &mut ignored);
        assert_close(dynamics.angle.constant, 0.5);
        assert!(ignored.is_empty(), "{ignored:?}");
    }

    #[test]
    fn texture_strength_curve_is_applied_and_not_reported() {
        let mut ignored = Vec::new();
        let settings = settings_with(vec![(OptionKind::TextureStrength, curve_option(true, true, 0.8, 0, vec![sensor("pressure", Vec::new())]))]);
        let (dynamics, _) = build_dynamics(&settings, false, &mut ignored);
        assert!(dynamics.texture_strength.is_active());
        assert_close(dynamics.texture_strength.constant, 1.0);
        assert!(ignored.is_empty(), "{ignored:?}");
        assert_close(texture_strength(settings.option(OptionKind::TextureStrength)), 0.8);
    }

    #[test]
    fn fuzzy_sensors_load_as_additive_mappings() {
        let mut ignored = Vec::new();
        let settings = settings_with(vec![
            (OptionKind::Size, curve_option(true, true, 1.0, 0, vec![sensor("fuzzy", Vec::new())])),
            (OptionKind::Rotation, curve_option(true, true, 1.0, 0, vec![sensor("fuzzystroke", Vec::new())])),
        ]);
        let (dynamics, _) = build_dynamics(&settings, false, &mut ignored);
        assert_eq!(dynamics.size.mappings[0].sensor, SensorType::Fuzzy);
        assert_eq!(dynamics.angle.mappings[0].sensor, SensorType::FuzzyStroke);
        assert!(ignored.is_empty(), "{ignored:?}");
    }

    #[test]
    fn opacity_curve_strength_is_not_folded_again() {
        let mut ignored = Vec::new();
        let settings = settings_with(vec![(OptionKind::Opacity, curve_option(true, true, 0.5, 0, vec![sensor("pressure", Vec::new())]))]);
        let (dynamics, _) = build_dynamics(&settings, false, &mut ignored);
        assert_close(dynamics.opacity.mappings[0].max_output, 1.0);
        assert!(ignored.is_empty(), "{ignored:?}");
    }

    #[test]
    fn texture_modes_use_krita_numbers() {
        // KisTextureOptionData.h:29-45 gives MULTIPLY 0, SUBTRACT 1, DARKEN 4, OVERLAY 5.
        assert_eq!(texture_blend_mode(0), Some(TextureBlendMode::Multiply));
        assert_eq!(texture_blend_mode(1), Some(TextureBlendMode::Subtract));
        assert_eq!(texture_blend_mode(4), Some(TextureBlendMode::Darken));
        assert_eq!(texture_blend_mode(5), Some(TextureBlendMode::Overlay));
    }

    #[test]
    fn texture_modes_without_an_engine_equivalent_are_unsupported() {
        // 2 LIGHTNESS, 3 GRADIENT, 6..=15 are Krita modes the engine does not have. 16 is out of range.
        for mode in [2u8, 3, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 255] {
            assert_eq!(texture_blend_mode(mode), None, "mode {mode}");
        }
    }

    fn settings_with(options: Vec<(OptionKind, CurveOption)>) -> KppSettings {
        let mut settings = plain_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 1.0, 0.1, 0.0)));
        settings.options = options;
        settings
    }

    /// Krita per-dab values, computed offline from the XML with Krita's natural spline sampled into
    /// 256 entries, linear interpolation, `sizeLikeValue` (clamp to [0, 1]) and the curve-combine rules.
    /// Size and opacity use strength 1. Flow uses `FlowValue` as its constant. Pressure is one dab, so
    /// Krita's `pressureIn` (stroke max pressure) equals the current pressure.
    fn dab_multiplier(config: &BrushConfig, kind: OptionKind, pressure: f32) -> f32 {
        let fuzzy = FuzzyDab::new(7, 0);
        let event = pressure_event(pressure);
        let property = match kind {
            OptionKind::Size => &config.dynamics.size,
            OptionKind::Opacity => &config.dynamics.opacity,
            _ => &config.dynamics.flow,
        };
        let (base, stream) = match kind {
            OptionKind::Size => (1.0, FuzzyStream::Size),
            OptionKind::Opacity => (config.opacity, FuzzyStream::Opacity),
            _ => (config.flow, FuzzyStream::Flow),
        };
        base * property.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy, stream)
    }

    #[test]
    fn sketch_2b_pencil_matches_krita_per_dab_values() {
        let config = load(&preset(SKETCH_2B_PENCIL)).config;
        let size = [0.303517, 0.458291, 0.613065, 0.767839, 1.0];
        // Opacity uses the common curve (UseSameCurve = true).
        let opacity = [0.077306, 0.308811, 0.725077, 1.0, 1.0];
        let flow = [0.048748, 0.044228, 0.075565, 0.166665, 0.431457];
        for (index, pressure) in CHECK_PRESSURES.iter().enumerate() {
            assert_close(dab_multiplier(&config, OptionKind::Size, *pressure), size[index]);
            assert_close(dab_multiplier(&config, OptionKind::Opacity, *pressure), opacity[index]);
            assert_close(dab_multiplier(&config, OptionKind::Flow, *pressure), flow[index]);
        }
    }

    #[test]
    fn sketch_2b_shader_matches_krita_per_dab_values() {
        let config = load(&preset(SKETCH_2B_SHADER)).config;
        let size = [0.210992, 0.585120, 0.827703, 0.946303, 1.0];
        let opacity = [0.300231, 0.806300, 1.0, 1.0, 1.0];
        let flow = [0.003455, 0.016027, 0.045590, 0.105492, 0.295176];
        for (index, pressure) in CHECK_PRESSURES.iter().enumerate() {
            assert_close(dab_multiplier(&config, OptionKind::Size, *pressure), size[index]);
            assert_close(dab_multiplier(&config, OptionKind::Opacity, *pressure), opacity[index]);
            assert_close(dab_multiplier(&config, OptionKind::Flow, *pressure), flow[index]);
        }
    }

    #[test]
    #[ignore = "Krita pressureIn (stroke max pressure) sensor is not implemented; the pencil is shown with the curve only"]
    fn sketch_grainy_size_is_pressure_max_pressure_in_times_fuzzy() {
        let config = load(&preset(SKETCH_GRAINY)).config;
        // Scaling = max(sensor curve(p), pressureIn = p) with curveMode max. Fuzzy adds 0.5 * (1 + additive).
        let scaling = [0.1, 0.371889, 0.830836, 0.987810, 1.0];
        for (index, pressure) in CHECK_PRESSURES.iter().enumerate() {
            let fuzzy = FuzzyDab::new(7, 0);
            let event = pressure_event(*pressure);
            let parts = config.dynamics.size.parts(&event, 0.0, 0.0, 0.0, 0.0, fuzzy, FuzzyStream::Size);
            assert_close(parts.scaling, scaling[index]);
            let expected = (scaling[index] * 0.5 * (1.0 + parts.additive)).clamp(0.0, 1.0);
            assert_close(dab_multiplier(&config, OptionKind::Size, *pressure), expected);
        }
    }

    /// `c) SK2-07 Ghost Lines.kpp` texture params, as Krita writes them: Subtract, brightness -0.07,
    /// contrast 1.47, NeutralPoint 0.62, cutoff 0..254 (policy 0), offsets 45/152 with random flags on.
    fn ghost_lines_texture() -> Texture {
        Texture {
            enabled: true,
            pattern_file: "Graphite_RealGrain_01.png".into(),
            scale: 1.0,
            brightness: -0.07,
            contrast: 1.47,
            invert: false,
            mode: 1,
            offset_x: 45,
            offset_y: 152,
            random_offset_x: true,
            random_offset_y: true,
            neutral_point: 0.62,
            cutoff_left: 0.0,
            cutoff_right: 254.0,
            cutoff_policy: 0,
            use_soft_texturing: false,
            auto_invert_on_erase: true,
            pattern_md5: None,
        }
    }

    #[test]
    fn ghost_lines_texture_params_reach_the_engine() {
        let pattern = PatternData::from_grayscale(2, 2, vec![0, 255, 255, 0]);
        let config = texture_config(&ghost_lines_texture(), TextureBlendMode::Subtract, pattern.clone(), 1.0, false);
        assert_eq!((config.offset_x, config.offset_y), (45, 152));
        assert!(config.random_offset_x && config.random_offset_y);
        assert_close(config.brightness, -0.07);
        assert_close(config.contrast, 1.47);
        assert_close(config.neutral_point, 0.62);
        assert_close(config.cutoff_right, 254.0 / 255.0);
        assert_eq!(config.cutoff_policy, TextureCutoffPolicy::Off);
        assert!(!config.use_soft_texturing && !config.invert);
        // AutoInvertOnErase flips Invert only while the brush erases.
        assert!(!texture_config(&ghost_lines_texture(), TextureBlendMode::Subtract, pattern.clone(), 1.0, false).invert);
        assert!(texture_config(&ghost_lines_texture(), TextureBlendMode::Subtract, pattern, 1.0, true).invert);
    }
}

#[cfg(test)]
mod painted_tests {
    use super::*;
    use crate::brush::kpp::{CurveOption, Tip, TipShape};

    fn settings_with(tip: Option<Tip>, options: Vec<(OptionKind, CurveOption)>) -> KppSettings {
        KppSettings {
            name: "Painted".to_string(),
            paintop_id: PIXEL_PAINTOP.to_string(),
            tip,
            airbrush: false,
            erase: false,
            scatter_axis_x: true,
            scatter_axis_y: true,
            options,
            texture: None,
            paint_op_action: None,
            laya_smoothing: None,
            laya_tags: None,
            precision_level: None,
            precision_auto: None,
        }
    }

    fn auto_tip() -> Tip {
        Tip {
            shape: TipShape::Auto { diameter: 10.0, ratio: 1.0, hfade: 1.0, vfade: 1.0, mask_id: "default".into(), shape_type: "circle".into(), antialias: true, spikes: 2.0 },
            spacing: 0.1,
            auto_spacing: false,
            angle: 0.0,
            density: 1.0,
            randomness: 0.0,
        }
    }

    fn painted_of(settings: &KppSettings) -> Vec<OptionKind> {
        load_brush(settings, &BrushConfig::default(), &BrushAssets::default()).painted
    }

    #[test]
    fn base_values_and_stored_strengths_are_painted_but_unchecked_scatter_is_not() {
        let unchecked = CurveOption { checked: false, use_curve: false, strength: 2.0, mode: 0, sensors: Vec::new() };
        let settings = settings_with(Some(auto_tip()), vec![(OptionKind::Scatter, unchecked)]);
        let painted = painted_of(&settings);
        assert_eq!(painted, vec![OptionKind::Size, OptionKind::Rotation, OptionKind::Softness, OptionKind::Spacing, OptionKind::Ratio]);
    }

    #[test]
    fn checked_scatter_and_stored_flow_are_painted() {
        let scatter = CurveOption { checked: true, use_curve: false, strength: 0.4, mode: 0, sensors: Vec::new() };
        let flow = CurveOption { checked: true, use_curve: false, strength: 0.6, mode: 0, sensors: Vec::new() };
        let settings = settings_with(None, vec![(OptionKind::Scatter, scatter), (OptionKind::Flow, flow)]);
        let painted = painted_of(&settings);
        assert!(painted.contains(&OptionKind::Scatter) && painted.contains(&OptionKind::Flow));
    }
}
