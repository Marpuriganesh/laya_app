//! Pure mapping from a parsed Krita preset to the DTO the frontend reads.
//! No file IO here: the command resolves the predefined tip width and passes it in.

use serde::{Deserialize, Serialize};
use sketch_core::brush::kpp::{CurveOption, CurvePoint, KppSettings, OptionKind, Sensor, Tip, TipShape};
use sketch_core::brush::resource::parse_gih_width;

const ENGINE_ID: &str = "pixelbrush";
const PAINTOP_PIXEL: &str = "paintbrush";
/// Used when the preset has no usable tip size.
const FALLBACK_DIAMETER: f32 = 20.0;
/// Used when the preset has no tip, so there is no spacing to read.
const FALLBACK_SPACING: f32 = 0.1;

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PresetListDto {
    pub presets: Vec<PresetDto>,
    pub warnings: Vec<PresetWarningDto>,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PresetWarningDto {
    pub id: String,
    pub message: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PresetDto {
    pub preset_id: String,
    pub display_name: String,
    pub engine_type: String,
    /// Read-only for the frontend: edits never send thumbnail bytes back.
    #[serde(skip_deserializing)]
    pub thumbnail_png_data: Vec<u8>,
    pub tags: Vec<String>,
    /// `laya_smoothing` parsed as JSON; `null` when absent or not JSON.
    pub smoothing_config: Option<serde_json::Value>,
    pub warning: Option<String>,
    /// False when the preset's engine cannot be painted with yet. The library shows it as coming soon.
    #[serde(skip_deserializing)]
    pub engine_supported: bool,
    pub engine_parameters: EngineParametersDto,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EngineParametersDto {
    pub engine_id: String,
    pub brush_tip: BrushTipDto,
    pub base_size_px: f32,
    pub spacing_fraction: f32,
    pub softness: f32,
    pub base_opacity: f32,
    pub base_flow: f32,
    pub scatter_amplitude: f32,
    /// Krita `Scattering/AxisX`: scatter along the stroke direction.
    pub scatter_x: bool,
    /// Krita `Scattering/AxisY`: scatter across the stroke direction.
    pub scatter_y: bool,
    pub is_airbrush_mode: bool,
    pub size_dynamics: Option<DynamicsDto>,
    pub opacity_dynamics: Option<DynamicsDto>,
    pub flow_dynamics: Option<DynamicsDto>,
    pub scatter_dynamics: Option<DynamicsDto>,
    pub angle_dynamics: Option<DynamicsDto>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BrushTipDto {
    pub tip_type: String,
    pub diameter: f32,
    /// `1 - softness`: a hard preset has hardness 1.
    pub hardness: f32,
    pub aspect_ratio: f32,
    pub angle_radians: f32,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DynamicsDto {
    pub sensor_input: String,
    pub curve_points: Vec<CurvePointDto>,
    pub is_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CurvePointDto {
    pub input_value: f32,
    pub output_value: f32,
    /// Krita corner knot. Missing in older payloads means smooth.
    #[serde(default)]
    pub is_corner: bool,
}

/// One file knot as the DTO the frontend and the preset apply path use.
pub fn curve_point_dto(point: &CurvePoint) -> CurvePointDto {
    CurvePointDto { input_value: point.input, output_value: point.output, is_corner: point.is_corner }
}

/// Tip values after the Krita tip shape is resolved to the app's generated-tip form.
#[derive(Debug, PartialEq)]
struct ResolvedTip {
    diameter: f32,
    aspect_ratio: f32,
    softness: f32,
    angle: f32,
    spacing: f32,
    warning: Option<String>,
}

/// Maps one preset. `tip_width` is the pixel width of the predefined tip image, if it was read.
pub fn preset_dto(id: &str, settings: &KppSettings, thumbnail: Vec<u8>, tip_width: Option<u32>) -> PresetDto {
    let tip = resolve_tip(settings.tip.as_ref(), tip_width);
    PresetDto {
        preset_id: id.to_string(),
        display_name: settings.name.clone(),
        engine_type: ENGINE_ID.to_string(),
        thumbnail_png_data: thumbnail,
        tags: split_tags(settings.laya_tags.as_deref()),
        smoothing_config: settings.laya_smoothing.as_deref().and_then(|text| serde_json::from_str(text).ok()),
        warning: join_warnings(tip.warning.clone(), paintop_warning(&settings.paintop_id)),
        engine_supported: settings.paintop_id == PAINTOP_PIXEL,
        engine_parameters: engine_parameters(settings, &tip),
    }
}

fn engine_parameters(settings: &KppSettings, tip: &ResolvedTip) -> EngineParametersDto {
    EngineParametersDto {
        engine_id: ENGINE_ID.to_string(),
        brush_tip: BrushTipDto {
            tip_type: "generated".to_string(),
            diameter: tip.diameter,
            hardness: 1.0 - tip.softness,
            aspect_ratio: tip.aspect_ratio,
            angle_radians: tip.angle,
        },
        base_size_px: tip.diameter,
        spacing_fraction: tip.spacing,
        softness: tip.softness,
        base_opacity: strength_or_one(settings, OptionKind::Opacity),
        base_flow: strength_or_one(settings, OptionKind::Flow),
        scatter_amplitude: scatter_amplitude(settings),
        scatter_x: settings.scatter_axis_x,
        scatter_y: settings.scatter_axis_y,
        is_airbrush_mode: settings.airbrush,
        size_dynamics: dynamics(settings.option(OptionKind::Size)),
        opacity_dynamics: dynamics(settings.option(OptionKind::Opacity)),
        flow_dynamics: dynamics(settings.option(OptionKind::Flow)),
        scatter_dynamics: dynamics(settings.option(OptionKind::Scatter)),
        angle_dynamics: dynamics(settings.option(OptionKind::Rotation)),
    }
}

fn resolve_tip(tip: Option<&Tip>, tip_width: Option<u32>) -> ResolvedTip {
    let Some(tip) = tip else {
        return round_tip(FALLBACK_DIAMETER, FALLBACK_SPACING, 0.0, Some("no brush tip; shown as round".to_string()));
    };
    match &tip.shape {
        TipShape::Auto { diameter, ratio, hfade, .. } => ResolvedTip {
            diameter: *diameter,
            aspect_ratio: *ratio,
            // Krita fade is `1 - softness`.
            softness: 1.0 - hfade,
            angle: tip.angle,
            spacing: tip.spacing,
            warning: None,
        },
        TipShape::Predefined { scale, .. } => match tip_width {
            // Krita sizes a bitmap tip as `scale * image width`.
            Some(width) => ResolvedTip {
                diameter: scale * width as f32,
                aspect_ratio: 1.0,
                softness: 0.0,
                angle: tip.angle,
                spacing: tip.spacing,
                warning: Some("predefined tip shown as round".to_string()),
            },
            None => ResolvedTip {
                angle: tip.angle,
                spacing: tip.spacing,
                ..round_tip(FALLBACK_DIAMETER, FALLBACK_SPACING, 0.0, Some("predefined tip file unreadable; shown as round".to_string()))
            },
        },
    }
}

fn round_tip(diameter: f32, spacing: f32, angle: f32, warning: Option<String>) -> ResolvedTip {
    ResolvedTip { diameter, aspect_ratio: 1.0, softness: 0.0, angle, spacing, warning }
}

fn paintop_warning(paintop_id: &str) -> Option<String> {
    (paintop_id != PAINTOP_PIXEL).then(|| "unsupported engine".to_string())
}

/// Joins the present warnings with "; ". Returns `None` when there are none.
fn join_warnings(first: Option<String>, second: Option<String>) -> Option<String> {
    let parts: Vec<String> = [first, second].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// Splits `a,b,c` into trimmed, non-empty tags. Missing or blank input gives `[]`.
pub(crate) fn split_tags(laya_tags: Option<&str>) -> Vec<String> {
    laya_tags
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_string)
        .collect()
}

fn strength_or_one(settings: &KppSettings, kind: OptionKind) -> f32 {
    settings.option(kind).map_or(1.0, |option| option.strength)
}

/// Scatter only applies when its checkbox is on.
fn scatter_amplitude(settings: &KppSettings) -> f32 {
    settings.option(OptionKind::Scatter).filter(|option| option.checked).map_or(0.0, |option| option.strength)
}

/// A dynamics curve applies only when the option is checked, uses its curve and has a sensor.
/// Only the first sensor is used.
fn dynamics(option: Option<&CurveOption>) -> Option<DynamicsDto> {
    let option = option?;
    if !(option.checked && option.use_curve) {
        return None;
    }
    let sensor: &Sensor = option.sensors.first()?;
    Some(DynamicsDto {
        sensor_input: sensor_input_name(&sensor.id)?.to_string(),
        curve_points: curve_points(&sensor.curve),
        is_enabled: true,
    })
}

/// Krita sensor id and the app's sensor input name. Used both ways by the mapping.
const SENSOR_INPUTS: [(&str, &str); 11] = [
    ("pressure", "pressure"),
    ("xtilt", "tiltX"),
    ("ytilt", "tiltY"),
    ("declination", "tilt_elevation"),
    ("ascension", "tilt_azimuth"),
    ("speed", "speed"),
    ("drawingangle", "stroke_direction"),
    ("rotation", "rotation"),
    ("fuzzy", "random"),
    ("distance", "distance"),
    ("fade", "fade"),
];

/// Maps a Krita sensor id to the app's sensor input name. `None` for unknown sensors.
fn sensor_input_name(sensor_id: &str) -> Option<&'static str> {
    SENSOR_INPUTS.iter().find(|(id, _)| *id == sensor_id).map(|(_, input)| *input)
}

/// The reverse of `sensor_input_name`. `None` for unknown input names.
pub(crate) fn sensor_id_for_input(sensor_input: &str) -> Option<&'static str> {
    SENSOR_INPUTS.iter().find(|(_, input)| *input == sensor_input).map(|(id, _)| *id)
}

/// An empty Krita curve is linear: `(0,0)` to `(1,1)`.
fn curve_points(curve: &[CurvePoint]) -> Vec<CurvePointDto> {
    let linear = [CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)];
    let points: &[CurvePoint] = if curve.is_empty() { &linear } else { curve };
    points.iter().map(curve_point_dto).collect()
}

/// Reads the pixel width of a predefined tip file from its bytes. PNG: big-endian `u32` at
/// byte 16 (IHDR width). GBR: big-endian `u32` at byte 8. GIH: the `cellwidth:` text header
/// (see `parse_gih_width`). Returns `None` if the file is too short, has the wrong signature,
/// or the width is zero.
pub fn parse_tip_width(file_name: &str, bytes: &[u8]) -> Option<u32> {
    const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    let lower = file_name.to_ascii_lowercase();
    let width = if lower.ends_with(".png") {
        if !bytes.starts_with(PNG_SIGNATURE) {
            return None;
        }
        read_be_u32(bytes, 16)?
    } else if lower.ends_with(".gbr") {
        read_be_u32(bytes, 8)?
    } else if lower.ends_with(".gih") {
        parse_gih_width(bytes)?
    } else {
        return None;
    };
    (width > 0).then_some(width)
}

fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let field = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes([field[0], field[1], field[2], field[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sketch_core::brush::kpp::{CurvePoint, KppDocument};

    const STUDIO_PEN: &[u8] = include_bytes!("../../../resources/presets/studio_pen.kpp");
    const TECHNICAL_PENCIL: &[u8] = include_bytes!("../../../resources/presets/technical_pencil.kpp");
    const CALLIGRAPHY_PEN: &[u8] = include_bytes!("../../../resources/presets/calligraphy_pen.kpp");
    const SOFT_AIRBRUSH: &[u8] = include_bytes!("../../../resources/presets/soft_airbrush.kpp");

    fn map(id: &str, bytes: &[u8]) -> PresetDto {
        let settings = KppDocument::parse(bytes).unwrap().settings().unwrap();
        preset_dto(id, &settings, bytes.to_vec(), None)
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
    }

    fn dynamics(sensor_input: &str, curve: &[(f32, f32)]) -> DynamicsDto {
        DynamicsDto {
            sensor_input: sensor_input.to_string(),
            curve_points: curve.iter().map(|&(input_value, output_value)| CurvePointDto { input_value, output_value, is_corner: false }).collect(),
            is_enabled: true,
        }
    }

    fn auto_settings(paintop: &str, tip: Option<Tip>) -> KppSettings {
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

    fn auto_tip(diameter: f32, ratio: f32, hfade: f32, spacing: f32, angle: f32) -> Tip {
        Tip { shape: TipShape::Auto { diameter, ratio, hfade, vfade: hfade, mask_id: "default".into(), shape_type: "circle".into(), antialias: true, spikes: 2.0 }, spacing, auto_spacing: false, angle, density: 1.0, randomness: 0.0 }
    }

    fn curve_option(checked: bool, use_curve: bool, strength: f32, sensors: Vec<Sensor>) -> CurveOption {
        CurveOption { checked, use_curve, strength, mode: 0, sensors }
    }

    fn sensor(id: &str, curve: Vec<CurvePoint>) -> Sensor {
        Sensor { id: id.into(), curve, angle_offset_deg: 0.0 }
    }

    #[test]
    fn studio_pen_maps_to_expected_values() {
        let dto = map("studio_pen.kpp", STUDIO_PEN);
        assert_eq!(dto.preset_id, "studio_pen.kpp");
        assert_eq!(dto.display_name, "Studio Pen");
        assert_eq!(dto.engine_type, "pixelbrush");
        assert_eq!(dto.tags, ["Inking", "Default"]);
        assert_eq!(dto.warning, None);
        assert_eq!(dto.smoothing_config.as_ref().unwrap()["mode"], "movingAverage");
        let params = &dto.engine_parameters;
        assert_eq!(params.engine_id, "pixelbrush");
        assert_eq!(params.brush_tip.tip_type, "generated");
        assert_close(params.brush_tip.diameter, 24.0);
        assert_close(params.brush_tip.hardness, 0.85);
        assert_close(params.brush_tip.aspect_ratio, 1.0);
        assert_close(params.brush_tip.angle_radians, 0.0);
        assert_close(params.base_size_px, 24.0);
        assert_close(params.spacing_fraction, 0.12);
        assert_close(params.softness, 0.15);
        assert_close(params.base_opacity, 1.0);
        assert_close(params.base_flow, 1.0);
        assert!(!params.is_airbrush_mode);
        assert_eq!(params.size_dynamics, Some(dynamics("pressure", &[(0.0, 0.15), (1.0, 1.0)])));
        assert_eq!(params.opacity_dynamics, None);
        assert_eq!(params.flow_dynamics, None);
    }

    #[test]
    fn technical_pencil_maps_to_expected_values() {
        let dto = map("technical_pencil.kpp", TECHNICAL_PENCIL);
        assert_eq!(dto.display_name, "Technical Pencil");
        assert_eq!(dto.tags, ["Pencils"]);
        assert_eq!(dto.warning, None);
        let params = &dto.engine_parameters;
        assert_close(params.brush_tip.diameter, 8.0);
        assert_close(params.spacing_fraction, 0.08);
        assert_close(params.softness, 0.30);
        assert_close(params.base_opacity, 0.85);
        assert_close(params.base_flow, 0.9);
        assert_eq!(params.size_dynamics, Some(dynamics("pressure", &[(0.0, 0.3), (1.0, 1.0)])));
        assert_eq!(params.opacity_dynamics, Some(dynamics("pressure", &[(0.0, 0.2), (1.0, 1.0)])));
        assert_eq!(params.flow_dynamics, None);
    }

    #[test]
    fn calligraphy_pen_maps_to_expected_values() {
        let dto = map("calligraphy_pen.kpp", CALLIGRAPHY_PEN);
        assert_eq!(dto.display_name, "Calligraphy Pen");
        assert_eq!(dto.smoothing_config.as_ref().unwrap()["mode"], "streamline");
        let params = &dto.engine_parameters;
        assert_close(params.brush_tip.diameter, 28.0);
        assert_close(params.brush_tip.aspect_ratio, 0.6);
        assert_close(params.brush_tip.hardness, 0.90);
        assert_close(params.brush_tip.angle_radians, 0.785);
        assert_close(params.spacing_fraction, 0.08);
        assert_eq!(params.size_dynamics, Some(dynamics("pressure", &[(0.0, 0.1), (1.0, 1.0)])));
        assert_eq!(params.opacity_dynamics, None);
    }

    #[test]
    fn soft_airbrush_maps_to_expected_values() {
        let dto = map("soft_airbrush.kpp", SOFT_AIRBRUSH);
        assert_eq!(dto.display_name, "Soft Airbrush");
        assert_eq!(dto.tags, ["Airbrush"]);
        let params = &dto.engine_parameters;
        assert!(params.is_airbrush_mode);
        assert_close(params.brush_tip.diameter, 64.0);
        assert_close(params.softness, 0.85);
        assert_close(params.spacing_fraction, 0.08);
        assert_close(params.base_opacity, 0.70);
        assert_close(params.base_flow, 0.60);
        assert_eq!(params.opacity_dynamics, Some(dynamics("pressure", &[(0.0, 0.1), (1.0, 1.0)])));
        assert_eq!(params.size_dynamics, None);
        assert_eq!(params.flow_dynamics, None);
    }

    #[test]
    fn predefined_png_tip_uses_ihdr_width() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&37u32.to_be_bytes());
        assert_eq!(parse_tip_width("chalk.png", &png), Some(37));
        assert_eq!(parse_tip_width("CHALK.PNG", &png), Some(37));
    }

    #[test]
    fn predefined_gbr_tip_uses_header_width() {
        let mut gbr = Vec::new();
        gbr.extend_from_slice(&28u32.to_be_bytes());
        gbr.extend_from_slice(&12u32.to_be_bytes());
        gbr.extend_from_slice(&12u32.to_be_bytes());
        assert_eq!(parse_tip_width("bokey_circle.gbr", &gbr), Some(12));
    }

    #[test]
    fn real_sk2_01_gih_tip_maps_to_15_px_everywhere() {
        let preset_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test-brushes/_sweep/bundles/Sketch_V2/paintoppresets/c) SK2-01 2B Details.kpp");
        let tip_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test-brushes/_sweep/bundles/Sketch_V2/brushes/circle_hard_eroded.gih");
        let (Ok(preset_bytes), Ok(tip_bytes)) = (std::fs::read(preset_path), std::fs::read(tip_path)) else {
            return; // the test-brushes bundle is optional
        };
        let settings = KppDocument::parse(&preset_bytes).unwrap().settings().unwrap();
        let width = parse_tip_width("circle_hard_eroded.gih", &tip_bytes);
        assert_eq!(width, Some(256));
        // List DTO (base size) and studio snapshot (file size) must both read 15.
        // The file stores scale as 0.0585938, so the product is 15.000012: allow 1e-3 px.
        let list_size = preset_dto("sk2-01", &settings, Vec::new(), width).engine_parameters.base_size_px;
        let studio_size = crate::studio_edit::file_size(&settings, width).unwrap();
        assert!((list_size - 15.0).abs() < 1e-3, "list {list_size}");
        assert!((studio_size - 15.0).abs() < 1e-3, "studio {studio_size}");
    }

    #[test]
    fn malformed_gih_tip_files_have_no_width() {
        assert_eq!(parse_tip_width("short.gih", &[0u8; 5]), None);
        assert_eq!(parse_tip_width("nonewline.gih", b"Name cellwidth:256"), None);
        assert_eq!(parse_tip_width("zero.gih", b"Name\n3 cellwidth:0\n"), None);
        assert_eq!(parse_tip_width("binary.gih", &[0xffu8; 64]), None);
    }

    #[test]
    fn truncated_or_wrong_tip_files_have_no_width() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&[0, 0, 0, 13, b'I', b'H']);
        assert_eq!(parse_tip_width("short.png", &png), None);
        assert_eq!(parse_tip_width("short.gbr", &[0, 0, 0, 2]), None);
        assert_eq!(parse_tip_width("fake.png", &[0u8; 32]), None);
        assert_eq!(parse_tip_width("other.jpg", &[0u8; 32]), None);
        assert_eq!(parse_tip_width("zero.gbr", &[0u8, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn predefined_tip_uses_scale_times_width_as_round() {
        let mut settings = auto_settings("paintbrush", None);
        settings.tip = Some(Tip {
            shape: TipShape::Predefined { brush_type: "img".into(), filename: "chalk.png".into(), scale: 0.5, image: Default::default() },
            spacing: 0.2,
            auto_spacing: false, angle: 0.0, density: 1.0, randomness: 0.0,
        });
        let dto = preset_dto("p.kpp", &settings, Vec::new(), Some(40));
        let params = &dto.engine_parameters;
        assert_close(params.brush_tip.diameter, 20.0);
        assert_close(params.brush_tip.aspect_ratio, 1.0);
        assert_close(params.softness, 0.0);
        assert_close(params.spacing_fraction, 0.2);
        assert_eq!(dto.warning.as_deref(), Some("predefined tip shown as round"));
    }

    #[test]
    fn missing_predefined_tip_falls_back_to_twenty_with_warning() {
        let mut settings = auto_settings("paintbrush", None);
        settings.tip = Some(Tip {
            shape: TipShape::Predefined { brush_type: "img".into(), filename: "gone.gbr".into(), scale: 1.0, image: Default::default() },
            spacing: 0.1,
            auto_spacing: false, angle: 0.0, density: 1.0, randomness: 0.0,
        });
        let dto = preset_dto("p.kpp", &settings, Vec::new(), None);
        assert_close(dto.engine_parameters.brush_tip.diameter, 20.0);
        assert!(dto.warning.is_some());
    }

    #[test]
    fn missing_tip_uses_defaults_with_warning() {
        let dto = preset_dto("p.kpp", &auto_settings("paintbrush", None), Vec::new(), None);
        let params = &dto.engine_parameters;
        assert_close(params.brush_tip.diameter, 20.0);
        assert_close(params.spacing_fraction, 0.1);
        assert_close(params.softness, 0.0);
        assert!(dto.warning.is_some());
    }

    #[test]
    fn unsupported_engine_warning_joins_with_tip_warning() {
        let settings = auto_settings("colorsmudge", None);
        let dto = preset_dto("p.kpp", &settings, Vec::new(), None);
        assert_eq!(dto.warning.as_deref(), Some("no brush tip; shown as round; unsupported engine"));
        let auto = auto_settings("colorsmudge", Some(auto_tip(10.0, 1.0, 1.0, 0.1, 0.0)));
        assert_eq!(preset_dto("p.kpp", &auto, Vec::new(), None).warning.as_deref(), Some("unsupported engine"));
    }

    #[test]
    fn unknown_sensor_gives_null_dynamics() {
        let mut settings = auto_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 0.1, 0.0)));
        settings.options = vec![(OptionKind::Size, curve_option(true, true, 1.0, vec![sensor("bogus", Vec::new())]))];
        let dto = preset_dto("p.kpp", &settings, Vec::new(), None);
        assert_eq!(dto.engine_parameters.size_dynamics, None);
    }

    #[test]
    fn dynamics_need_checked_curve_and_only_first_sensor_counts() {
        let mut settings = auto_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 0.1, 0.0)));
        settings.options = vec![
            (OptionKind::Size, curve_option(false, true, 1.0, vec![sensor("pressure", Vec::new())])),
            (OptionKind::Opacity, curve_option(true, false, 1.0, vec![sensor("pressure", Vec::new())])),
            (OptionKind::Flow, curve_option(true, true, 1.0, vec![sensor("xtilt", vec![CurvePoint::new(0.5, 0.25)]), sensor("speed", Vec::new())])),
            (OptionKind::Rotation, curve_option(true, true, 1.0, vec![sensor("fuzzy", Vec::new())])),
        ];
        let params = preset_dto("p.kpp", &settings, Vec::new(), None).engine_parameters;
        assert_eq!(params.size_dynamics, None);
        assert_eq!(params.opacity_dynamics, None);
        assert_eq!(params.flow_dynamics, Some(dynamics("tiltX", &[(0.5, 0.25)])));
        assert_eq!(params.angle_dynamics, Some(dynamics("random", &[(0.0, 0.0), (1.0, 1.0)])));
    }

    #[test]
    fn scatter_axes_come_from_the_preset() {
        let mut settings = auto_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 0.1, 0.0)));
        let params = preset_dto("p.kpp", &settings, Vec::new(), None).engine_parameters;
        assert!(params.scatter_x && params.scatter_y, "Krita reads absent axes as on");
        settings.scatter_axis_y = false;
        let params = preset_dto("p.kpp", &settings, Vec::new(), None).engine_parameters;
        assert!(params.scatter_x && !params.scatter_y);
    }

    #[test]
    fn scatter_amplitude_needs_checkbox_and_absent_options_default() {
        let mut settings = auto_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 0.1, 0.0)));
        settings.options = vec![(OptionKind::Scatter, curve_option(false, false, 0.4, Vec::new()))];
        assert_close(preset_dto("p.kpp", &settings, Vec::new(), None).engine_parameters.scatter_amplitude, 0.0);
        settings.options = vec![(OptionKind::Scatter, curve_option(true, false, 0.4, Vec::new()))];
        assert_close(preset_dto("p.kpp", &settings, Vec::new(), None).engine_parameters.scatter_amplitude, 0.4);
        let params = preset_dto("p.kpp", &auto_settings("paintbrush", None), Vec::new(), None).engine_parameters;
        assert_close(params.base_opacity, 1.0);
        assert_close(params.base_flow, 1.0);
    }

    #[test]
    fn tags_and_smoothing_parse_leniently() {
        let mut settings = auto_settings("paintbrush", Some(auto_tip(10.0, 1.0, 1.0, 0.1, 0.0)));
        settings.laya_tags = Some(" , a ,,b,".into());
        settings.laya_smoothing = Some("not json".into());
        let dto = preset_dto("p.kpp", &settings, Vec::new(), None);
        assert_eq!(dto.tags, ["a", "b"]);
        assert_eq!(dto.smoothing_config, None);
        settings.laya_tags = Some(String::new());
        assert!(preset_dto("p.kpp", &settings, Vec::new(), None).tags.is_empty());
    }
}
