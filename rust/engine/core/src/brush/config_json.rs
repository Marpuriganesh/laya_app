//! JSON form of a whole `BrushConfig` for dev recordings. `config_to_json` writes every engine setting that
//! is plain data: scalars, enums, LUTs, stabilizers, tip and texture numbers, and all dynamics curves.
//! `apply_config_json` writes them back onto a config loaded from the same preset. Image data (tip mask,
//! texture pattern) is not in the JSON; it stays the loaded preset's and is checked by its dimensions only.

use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::blend::{ColorBlendMode, TextureBlendMode};
use super::config::{BrushConfig, PaintingMode};
use super::dynamics::{
    BrushDynamicsConfig, DynamicsCalculationMode, DynamicsCurve, PropertyDynamicsConfig, SensorDynamicsMapping, SensorType,
};
use super::krita_mask::AutoMaskShape;
use super::tip::BrushTipType;

const COLOR_BLEND_MODES: [ColorBlendMode; 23] = [
    ColorBlendMode::Normal, ColorBlendMode::Multiply, ColorBlendMode::Screen, ColorBlendMode::Overlay,
    ColorBlendMode::Darken, ColorBlendMode::Lighten, ColorBlendMode::ColorDodge, ColorBlendMode::ColorBurn,
    ColorBlendMode::Add, ColorBlendMode::LinearBurn, ColorBlendMode::Subtract, ColorBlendMode::HardLight,
    ColorBlendMode::SoftLight, ColorBlendMode::Difference, ColorBlendMode::Exclusion, ColorBlendMode::Divide,
    ColorBlendMode::VividLight, ColorBlendMode::LinearLight, ColorBlendMode::PinLight, ColorBlendMode::HardMix,
    ColorBlendMode::Behind, ColorBlendMode::Erase, ColorBlendMode::Parallel,
];

const TEXTURE_BLEND_MODES: [TextureBlendMode; 9] = [
    TextureBlendMode::Multiply, TextureBlendMode::Subtract, TextureBlendMode::Add, TextureBlendMode::Screen,
    TextureBlendMode::Overlay, TextureBlendMode::Divide, TextureBlendMode::Darken, TextureBlendMode::Lighten,
    TextureBlendMode::Parallel,
];

const SENSOR_NAMES: [(SensorType, &str); 12] = [
    (SensorType::Pressure, "pressure"),
    (SensorType::TiltElevation, "tilt_elevation"),
    (SensorType::TiltAzimuth, "tilt_azimuth"),
    (SensorType::XTilt, "x_tilt"),
    (SensorType::YTilt, "y_tilt"),
    (SensorType::Velocity, "velocity"),
    (SensorType::Distance, "distance"),
    (SensorType::Random, "random"),
    (SensorType::StrokeDirection, "stroke_direction"),
    (SensorType::InitialStrokeDirection, "initial_stroke_direction"),
    (SensorType::Fuzzy, "fuzzy"),
    (SensorType::FuzzyStroke, "fuzzy_stroke"),
];

/// Full JSON of the config's plain-data settings. Keys are stable; see `apply_config_json` for the reader.
pub fn config_to_json(config: &BrushConfig) -> Value {
    json!({
        "diameter": config.diameter,
        "spacing": config.spacing,
        "auto_spacing": config.auto_spacing,
        "softness": config.softness,
        "color": config.color,
        "opacity": config.opacity,
        "flow": config.flow,
        "size_by_pressure": config.size_by_pressure,
        "opacity_by_pressure": config.opacity_by_pressure,
        "is_erase": config.is_erase,
        "antialias": config.antialias,
        "auto_mask": if config.auto_mask == AutoMaskShape::Gauss { "gauss" } else { "circle" },
        "blend_mode": config.blend_mode as u8,
        "tip": tip_to_json(&config.tip_type),
        "texture": config.texture.as_ref().map(|texture| json!({
            "scale": texture.scale, "offset_x": texture.offset_x, "offset_y": texture.offset_y,
            "brightness": texture.brightness, "contrast": texture.contrast,
            "cutoff_left": texture.cutoff_left, "cutoff_right": texture.cutoff_right,
            "invert": texture.invert, "mode": texture.mode as u8, "strength": texture.strength,
            "random_offset_x": texture.random_offset_x, "random_offset_y": texture.random_offset_y,
            "neutral_point": texture.neutral_point, "cutoff_policy": texture.cutoff_policy as u8,
            "use_soft_texturing": texture.use_soft_texturing,
            "pattern_width": texture.pattern.width, "pattern_height": texture.pattern.height,
        })),
        "texture_by_pressure": config.texture_by_pressure,
        "pressure_lut": config.pressure_lut.as_ref().map(|lut| lut.to_vec()),
        "moving_average": {
            "enabled": config.moving_average.enabled, "window_ms": config.moving_average.window_ms,
            "velocity_multiplier": config.moving_average.velocity_multiplier, "weight": config.moving_average.weight,
        },
        "pull_string": {
            "enabled": config.pull_string.enabled, "max_string_length": config.pull_string.max_string_length,
            "velocity_multiplier": config.pull_string.velocity_multiplier, "catch_up_speed": config.pull_string.catch_up_speed,
            "base_deadzone": config.pull_string.base_deadzone, "connect_to_tip_on_release": config.pull_string.connect_to_tip_on_release,
            "pressure_smoothing": config.pull_string.pressure_smoothing, "weight": config.pull_string.weight,
        },
        "dynamics": dynamics_to_json(&config.dynamics),
        "painting_mode": if config.painting_mode == PaintingMode::Wash { "wash" } else { "buildup" },
    })
}

fn tip_to_json(tip: &BrushTipType) -> Value {
    match tip {
        BrushTipType::Auto { aspect_ratio, angle_radians } => json!({"kind": "auto", "aspect_ratio": aspect_ratio, "angle_radians": angle_radians}),
        BrushTipType::Predefined { tip_data, scale, angle_radians } => json!({
            "kind": "predefined", "scale": scale, "angle_radians": angle_radians,
            "width": tip_data.width, "height": tip_data.height,
        }),
    }
}

fn dynamics_to_json(dynamics: &BrushDynamicsConfig) -> Value {
    let mut map = Map::new();
    for (name, property) in property_list(dynamics) {
        map.insert(name.into(), property_to_json(property));
    }
    Value::Object(map)
}

fn property_to_json(property: &PropertyDynamicsConfig) -> Value {
    let mappings: Vec<Value> = property.mappings.iter().map(mapping_to_json).collect();
    json!({
        "calculation_mode": property.calculation_mode.as_str(),
        "constant": property.constant,
        "mappings": mappings,
    })
}

fn mapping_to_json(mapping: &SensorDynamicsMapping) -> Value {
    json!({
        "sensor": sensor_name(mapping.sensor),
        "enabled": mapping.enabled,
        "min_output": mapping.min_output,
        "max_output": mapping.max_output,
        "lut": mapping.curve.lut.to_vec(),
    })
}

/// Writes `json` onto `config`, replacing every field `config_to_json` writes. The tip and texture keep the
/// loaded image data, so a predefined tip or texture in the JSON needs the same kind in `config`.
/// Errors name the bad key; on error `config` may be partly written, so callers use a fresh copy.
pub fn apply_config_json(config: &mut BrushConfig, json: &Value) -> Result<(), String> {
    let root = json.as_object().ok_or("config must be a JSON object")?;
    config.diameter = num(root, "diameter")?;
    config.spacing = num(root, "spacing")?;
    // Takes recorded before this key existed have no `auto_spacing`. They keep the flag the loaded preset gave.
    if let Some(auto_spacing) = root.get("auto_spacing").and_then(Value::as_bool) {
        config.auto_spacing = auto_spacing;
    }
    config.softness = num(root, "softness")?;
    config.color = color(root)?;
    config.opacity = num(root, "opacity")?;
    config.flow = num(root, "flow")?;
    config.size_by_pressure = flag(root, "size_by_pressure")?;
    config.opacity_by_pressure = flag(root, "opacity_by_pressure")?;
    config.is_erase = flag(root, "is_erase")?;
    config.antialias = flag(root, "antialias")?;
    config.auto_mask = if text(root, "auto_mask")? == "gauss" { AutoMaskShape::Gauss } else { AutoMaskShape::Circle };
    config.blend_mode = color_blend(index(root, "blend_mode", COLOR_BLEND_MODES.len())?);
    config.tip_type = apply_tip(&config.tip_type, field(root, "tip")?)?;
    config.texture = apply_texture(config.texture.take(), root.get("texture").ok_or("missing texture")?)?;
    config.texture_by_pressure = flag(root, "texture_by_pressure")?;
    config.pressure_lut = lut_field(root.get("pressure_lut").ok_or("missing pressure_lut")?)?;
    config.moving_average = moving_average(field(root, "moving_average")?)?;
    config.pull_string = pull_string(field(root, "pull_string")?)?;
    config.dynamics = apply_dynamics(field(root, "dynamics")?)?;
    config.painting_mode = match text(root, "painting_mode")? {
        "wash" => PaintingMode::Wash,
        "buildup" => PaintingMode::Buildup,
        other => return Err(format!("unknown painting_mode '{other}'")),
    };
    Ok(())
}

fn apply_tip(current: &BrushTipType, value: &Value) -> Result<BrushTipType, String> {
    let map = value.as_object().ok_or("tip must be an object")?;
    match (text(map, "kind")?, current) {
        ("auto", _) => Ok(BrushTipType::Auto { aspect_ratio: num(map, "aspect_ratio")?, angle_radians: num(map, "angle_radians")? }),
        ("predefined", BrushTipType::Predefined { tip_data, .. }) => Ok(BrushTipType::Predefined {
            tip_data: Arc::clone(tip_data),
            scale: num(map, "scale")?,
            angle_radians: num(map, "angle_radians")?,
        }),
        ("predefined", _) => Err("tip is predefined in the snapshot but the loaded preset has no image tip".into()),
        (other, _) => Err(format!("unknown tip kind '{other}'")),
    }
}

fn apply_texture(current: Option<crate::brush::texture::TextureConfig>, value: &Value) -> Result<Option<crate::brush::texture::TextureConfig>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let map = value.as_object().ok_or("texture must be an object or null")?;
    let mut texture = current.ok_or("texture is in the snapshot but the loaded preset has no pattern")?;
    if texture.pattern.width != int(map, "pattern_width")? as u32 || texture.pattern.height != int(map, "pattern_height")? as u32 {
        return Err("texture pattern size differs from the snapshot".into());
    }
    texture.scale = num(map, "scale")?;
    texture.offset_x = int(map, "offset_x")? as i32;
    texture.offset_y = int(map, "offset_y")? as i32;
    texture.brightness = num(map, "brightness")?;
    texture.contrast = num(map, "contrast")?;
    texture.cutoff_left = num(map, "cutoff_left")?;
    texture.cutoff_right = num(map, "cutoff_right")?;
    texture.invert = flag(map, "invert")?;
    texture.mode = texture_blend(index(map, "mode", TEXTURE_BLEND_MODES.len())?);
    texture.strength = num(map, "strength")?;
    texture.random_offset_x = flag(map, "random_offset_x")?;
    texture.random_offset_y = flag(map, "random_offset_y")?;
    texture.neutral_point = num(map, "neutral_point")?;
    texture.cutoff_policy = crate::brush::texture::TextureCutoffPolicy::from_krita(index(map, "cutoff_policy", 3)? as u8);
    texture.use_soft_texturing = flag(map, "use_soft_texturing")?;
    Ok(Some(texture))
}

fn moving_average(value: &Value) -> Result<crate::stroke::MovingAverageConfig, String> {
    let map = value.as_object().ok_or("moving_average must be an object")?;
    Ok(crate::stroke::MovingAverageConfig {
        enabled: flag(map, "enabled")?,
        window_ms: num(map, "window_ms")?,
        velocity_multiplier: num(map, "velocity_multiplier")?,
        weight: num(map, "weight")?,
    })
}

fn pull_string(value: &Value) -> Result<crate::stroke::PullStringConfig, String> {
    let map = value.as_object().ok_or("pull_string must be an object")?;
    Ok(crate::stroke::PullStringConfig {
        enabled: flag(map, "enabled")?,
        max_string_length: num(map, "max_string_length")?,
        velocity_multiplier: num(map, "velocity_multiplier")?,
        catch_up_speed: num(map, "catch_up_speed")?,
        base_deadzone: num(map, "base_deadzone")?,
        connect_to_tip_on_release: flag(map, "connect_to_tip_on_release")?,
        pressure_smoothing: num(map, "pressure_smoothing")?,
        weight: num(map, "weight")?,
    })
}

/// Builds the dynamics from scratch: every property is replaced, so a snapshot never keeps a stale mapping.
fn apply_dynamics(value: &Value) -> Result<BrushDynamicsConfig, String> {
    let map = value.as_object().ok_or("dynamics must be an object")?;
    let mut dynamics = BrushDynamicsConfig::default();
    let BrushDynamicsConfig { size, opacity, flow, angle, jitter, softness, ratio, spacing, texture_strength } = &mut dynamics;
    let targets: [(&str, &mut PropertyDynamicsConfig); 9] = [
        ("size", size), ("opacity", opacity), ("flow", flow), ("angle", angle), ("jitter", jitter),
        ("softness", softness), ("ratio", ratio), ("spacing", spacing), ("texture_strength", texture_strength),
    ];
    for (name, target) in targets {
        *target = property_from_json(map.get(name).ok_or_else(|| format!("missing dynamics.{name}"))?)?;
    }
    Ok(dynamics)
}

fn property_from_json(value: &Value) -> Result<PropertyDynamicsConfig, String> {
    let map = value.as_object().ok_or("dynamics property must be an object")?;
    let mode_name = text(map, "calculation_mode")?;
    let calculation_mode = calc_mode(mode_name)?;
    let mappings = map.get("mappings").and_then(Value::as_array).ok_or("mappings must be an array")?;
    Ok(PropertyDynamicsConfig {
        mappings: mappings.iter().map(mapping_from_json).collect::<Result<_, _>>()?,
        calculation_mode,
        constant: num(map, "constant")?,
        // The JSON form does not carry the drawing-angle offset yet, so it is 0 here.
        drawing_angle_offset_deg: 0.0,
    })
}

fn mapping_from_json(value: &Value) -> Result<SensorDynamicsMapping, String> {
    let map = value.as_object().ok_or("mapping must be an object")?;
    let sensor_name = text(map, "sensor")?;
    let sensor = SENSOR_NAMES.iter().find(|(_, name)| *name == sensor_name).map(|(sensor, _)| *sensor).ok_or_else(|| format!("unknown sensor '{sensor_name}'"))?;
    let lut = lut_array(map.get("lut").ok_or("missing mapping lut")?)?;
    Ok(SensorDynamicsMapping {
        sensor,
        curve: DynamicsCurve::from_lut(lut),
        min_output: num(map, "min_output")?,
        max_output: num(map, "max_output")?,
        enabled: flag(map, "enabled")?,
    })
}

/// Every dynamics property with its JSON key, in a fixed order.
fn property_list(dynamics: &BrushDynamicsConfig) -> [(&'static str, &PropertyDynamicsConfig); 9] {
    [
        ("size", &dynamics.size), ("opacity", &dynamics.opacity), ("flow", &dynamics.flow),
        ("angle", &dynamics.angle), ("jitter", &dynamics.jitter), ("softness", &dynamics.softness),
        ("ratio", &dynamics.ratio), ("spacing", &dynamics.spacing), ("texture_strength", &dynamics.texture_strength),
    ]
}

fn sensor_name(sensor: SensorType) -> &'static str {
    SENSOR_NAMES.iter().find(|(known, _)| *known == sensor).map(|(_, name)| *name).unwrap_or("pressure")
}

fn calc_mode(name: &str) -> Result<DynamicsCalculationMode, String> {
    match name {
        "multiply" => Ok(DynamicsCalculationMode::Multiply),
        "add" => Ok(DynamicsCalculationMode::Add),
        "max" => Ok(DynamicsCalculationMode::Max),
        "min" => Ok(DynamicsCalculationMode::Min),
        other => Err(format!("unknown calculation_mode '{other}'")),
    }
}

fn lut_field(value: &Value) -> Result<Option<Box<[f32; 256]>>, String> {
    if value.is_null() {
        return Ok(None);
    }
    Ok(Some(Box::new(lut_array(value)?)))
}

fn lut_array(value: &Value) -> Result<[f32; 256], String> {
    let values = value.as_array().ok_or("LUT must be an array")?;
    if values.len() != 256 {
        return Err(format!("LUT must have 256 values, got {}", values.len()));
    }
    let mut lut = [0.0f32; 256];
    for (slot, item) in lut.iter_mut().zip(values) {
        *slot = item.as_f64().ok_or("LUT values must be numbers")? as f32;
    }
    Ok(lut)
}

fn color(map: &Map<String, Value>) -> Result<[u8; 4], String> {
    let values = field(map, "color")?.as_array().filter(|values| values.len() == 4).ok_or("color must be [r, g, b, a]")?;
    let mut rgba = [0u8; 4];
    for (slot, item) in rgba.iter_mut().zip(values) {
        *slot = item.as_u64().filter(|v| *v <= 255).ok_or("color channels must be 0..=255")? as u8;
    }
    Ok(rgba)
}

fn color_blend(position: usize) -> ColorBlendMode {
    COLOR_BLEND_MODES[position]
}

fn texture_blend(position: usize) -> TextureBlendMode {
    TEXTURE_BLEND_MODES[position]
}

fn field<'a>(map: &'a Map<String, Value>, key: &str) -> Result<&'a Value, String> {
    map.get(key).ok_or_else(|| format!("missing {key}"))
}

fn num(map: &Map<String, Value>, key: &str) -> Result<f32, String> {
    let value = field(map, key)?.as_f64().ok_or_else(|| format!("{key} must be a number"))?;
    if !value.is_finite() {
        return Err(format!("{key} must be finite"));
    }
    Ok(value as f32)
}

fn int(map: &Map<String, Value>, key: &str) -> Result<i64, String> {
    field(map, key)?.as_i64().ok_or_else(|| format!("{key} must be an integer"))
}

fn flag(map: &Map<String, Value>, key: &str) -> Result<bool, String> {
    field(map, key)?.as_bool().ok_or_else(|| format!("{key} must be true or false"))
}

fn text<'a>(map: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    field(map, key)?.as_str().ok_or_else(|| format!("{key} must be a string"))
}

/// An enum index that must lie in `0..count`.
fn index(map: &Map<String, Value>, key: &str, count: usize) -> Result<usize, String> {
    let position = int(map, key)?;
    if position < 0 || position as usize >= count {
        return Err(format!("{key} {position} is out of range 0..{count}"));
    }
    Ok(position as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::texture::{PatternData, TextureConfig, TextureCutoffPolicy};

    fn rich_config() -> BrushConfig {
        let mut config = BrushConfig::native_app_default();
        config.color = [10, 20, 30, 40];
        config.blend_mode = ColorBlendMode::Parallel;
        config.auto_mask = AutoMaskShape::Gauss;
        config.painting_mode = PaintingMode::Wash;
        config.pressure_lut = Some(Box::new(DynamicsCurve::soft_s_curve().lut.as_ref().clone()));
        config.texture = Some(TextureConfig {
            pattern: Arc::new(PatternData::from_grayscale(2, 2, vec![0, 255, 255, 0])),
            scale: 0.5, offset_x: -3, offset_y: 4, brightness: 0.25, contrast: 1.5,
            cutoff_left: 0.1, cutoff_right: 0.9, invert: true, mode: TextureBlendMode::Screen, strength: 0.75,
            random_offset_x: true, random_offset_y: false, neutral_point: 0.3,
            cutoff_policy: TextureCutoffPolicy::Opaque, use_soft_texturing: true,
        });
        config.dynamics.size.mappings.push(SensorDynamicsMapping {
            sensor: SensorType::TiltElevation,
            curve: DynamicsCurve::inverted(),
            min_output: 0.2,
            max_output: 0.8,
            enabled: true,
        });
        config.dynamics.opacity.calculation_mode = DynamicsCalculationMode::Max;
        config
    }

    #[test]
    fn json_round_trip_reproduces_every_written_field() {
        let original = rich_config();
        let json = config_to_json(&original);
        let mut target = rich_config();
        target.color = [0, 0, 0, 0];
        target.diameter = 1.0;
        target.dynamics = BrushDynamicsConfig::default();
        apply_config_json(&mut target, &json).unwrap();
        assert_eq!(config_to_json(&target), json);
        assert_eq!(target.dynamics, original.dynamics);
        assert_eq!(target.color, original.color);
        assert_eq!(target.blend_mode, ColorBlendMode::Parallel);
        assert_eq!(target.texture.as_ref().unwrap().offset_x, -3);
    }

    #[test]
    fn null_texture_and_lut_clear_them() {
        let mut config = rich_config();
        let mut json = config_to_json(&config);
        json["texture"] = Value::Null;
        json["pressure_lut"] = Value::Null;
        apply_config_json(&mut config, &json).unwrap();
        assert!(config.texture.is_none());
        assert!(config.pressure_lut.is_none());
    }

    #[test]
    fn out_of_range_and_unknown_values_are_rejected() {
        let base = config_to_json(&rich_config());
        let cases: Vec<(&str, Value, &str)> = vec![
            ("blend_mode", json!(23), "out of range"),
            ("blend_mode", json!(-1), "out of range"),
            ("color", json!([1, 2, 3, 256]), "0..=255"),
            ("painting_mode", json!("spray"), "unknown painting_mode"),
            ("diameter", json!("big"), "must be a number"),
            ("pressure_lut", json!([0.1]), "256"),
        ];
        for (key, value, message) in cases {
            let mut json = base.clone();
            json[key] = value;
            let error = apply_config_json(&mut rich_config(), &json).unwrap_err();
            assert!(error.contains(message), "{key}: {error}");
        }
    }

    #[test]
    fn unknown_sensor_and_missing_dynamics_are_rejected() {
        let mut json = config_to_json(&rich_config());
        json["dynamics"]["size"]["mappings"][0]["sensor"] = json!("laser");
        assert!(apply_config_json(&mut rich_config(), &json).unwrap_err().contains("unknown sensor"));
        let mut missing = config_to_json(&rich_config());
        missing["dynamics"].as_object_mut().unwrap().remove("flow");
        assert!(apply_config_json(&mut rich_config(), &missing).unwrap_err().contains("missing dynamics.flow"));
    }

    #[test]
    fn texture_needs_the_loaded_pattern_of_the_same_size() {
        let json = config_to_json(&rich_config());
        let mut no_pattern = rich_config();
        no_pattern.texture = None;
        assert!(apply_config_json(&mut no_pattern, &json).unwrap_err().contains("no pattern"));
        let mut other_size = rich_config();
        other_size.texture.as_mut().unwrap().pattern = Arc::new(PatternData::from_grayscale(3, 2, vec![0; 6]));
        assert!(apply_config_json(&mut other_size, &json).unwrap_err().contains("size differs"));
    }

    #[test]
    fn predefined_tip_needs_an_image_in_the_loaded_preset() {
        let mut json = config_to_json(&rich_config());
        json["tip"] = json!({"kind": "predefined", "scale": 1.0, "angle_radians": 0.0});
        assert!(apply_config_json(&mut rich_config(), &json).unwrap_err().contains("no image tip"));
        json["tip"] = json!({"kind": "triangle"});
        assert!(apply_config_json(&mut rich_config(), &json).unwrap_err().contains("unknown tip kind"));
    }

    #[test]
    fn non_object_input_is_rejected() {
        assert!(apply_config_json(&mut rich_config(), &json!([1])).is_err());
    }
}
