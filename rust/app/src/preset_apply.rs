//! Applies an edited `PresetDto` to a preset file: the reverse of `preset_dto`.
//! Only fields whose DTO value differs from the file's current DTO change, so every
//! other setting keeps its value (and `KppDocument::apply` writes only those fields).

use crate::preset_commands::{predefined_tip_width, predefined_tip_width_of};
use crate::preset_dto::{preset_dto, sensor_id_for_input, CurvePointDto, DynamicsDto, EngineParametersDto, PresetDto};
use crate::preset_store;
use crate::studio_edit::apply_edits;
use crate::studio_session::PresetEdits;
use sketch_core::brush::kpp::{CurveOption, CurvePoint, KppSettings, OptionKind, Sensor, Tip, TipShape};
use std::path::Path;

/// Smallest accepted size or aspect ratio. Zero would make the dab vanish.
const MIN_POSITIVE: f32 = 0.01;
/// Two DTO floats closer than this are the same setting.
const FLOAT_TOLERANCE: f32 = 1e-5;
const DYNAMICS_OPTIONS: [OptionKind; 5] =
    [OptionKind::Size, OptionKind::Opacity, OptionKind::Flow, OptionKind::Scatter, OptionKind::Rotation];
/// Sensor given to an option that the file does not have yet.
const DEFAULT_SENSOR_ID: &str = "pressure";

/// Writes the edited `preset` back to its own file (`preset.preset_id`).
/// Unsaved Studio `edits` of the preset win over the DTO for their fields.
pub fn overwrite_preset(presets_dir: &Path, brushes_dir: &Path, preset: &PresetDto, edits: &PresetEdits) -> Result<(), String> {
    let settings = edited_settings(presets_dir, brushes_dir, &preset.preset_id, preset, edits)?;
    preset_store::overwrite(presets_dir, &preset.preset_id, &settings).map_err(|error| error.to_string())
}

/// Saves the edited `preset` as a new file named after its display name. The source is not changed.
/// Returns the new preset id.
pub fn save_new_preset(
    presets_dir: &Path,
    brushes_dir: &Path,
    source_id: &str,
    preset: &PresetDto,
    edits: &PresetEdits,
) -> Result<String, String> {
    let settings = edited_settings(presets_dir, brushes_dir, source_id, preset, edits)?;
    let stem = file_stem_for(&preset.display_name);
    preset_store::save_new(presets_dir, source_id, &stem, &settings).map_err(|error| error.to_string())
}

/// Loads the current settings of `source_id` and applies the edit to them.
fn edited_settings(
    presets_dir: &Path,
    brushes_dir: &Path,
    source_id: &str,
    preset: &PresetDto,
    edits: &PresetEdits,
) -> Result<KppSettings, String> {
    let document = preset_store::load(presets_dir, source_id).map_err(|error| error.to_string())?;
    let current = document.settings().map_err(|error| error.to_string())?;
    let tip_width = predefined_tip_width(brushes_dir, current.tip.as_ref().map(|tip| &tip.shape));
    let mut settings = apply_dto(&current, preset, tip_width)?;
    apply_edits(&mut settings, edits, &|name| predefined_tip_width_of(brushes_dir, name))?;
    Ok(settings)
}

/// File stem for a new preset: letters, digits, space, `-` and `_` are kept, anything else
/// becomes `_`. The result is trimmed; an empty result becomes `brush`.
pub fn file_stem_for(display_name: &str) -> String {
    let replaced: String = display_name
        .chars()
        .map(|character| if character.is_alphanumeric() || matches!(character, ' ' | '-' | '_') { character } else { '_' })
        .collect();
    let trimmed = replaced.trim();
    if trimmed.is_empty() { "brush".to_string() } else { trimmed.to_string() }
}

/// Returns `current` with the fields of `incoming` that differ from the current DTO applied.
/// `tip_width` is the predefined tip image width, if known.
pub fn apply_dto(current: &KppSettings, incoming: &PresetDto, tip_width: Option<u32>) -> Result<KppSettings, String> {
    ensure_finite_numbers(incoming)?;
    let current_dto = preset_dto(&incoming.preset_id, current, Vec::new(), tip_width);
    let mut settings = current.clone();
    apply_identity(&mut settings, &current_dto, incoming);
    apply_tip(&mut settings, &current_dto.engine_parameters, &incoming.engine_parameters, tip_width);
    apply_values(&mut settings, &current_dto.engine_parameters, &incoming.engine_parameters);
    for kind in DYNAMICS_OPTIONS {
        let before = dynamics_of(&current_dto.engine_parameters, kind);
        let after = dynamics_of(&incoming.engine_parameters, kind);
        apply_dynamics(&mut settings, kind, before, after)?;
    }
    Ok(settings)
}

fn apply_identity(settings: &mut KppSettings, before: &PresetDto, after: &PresetDto) {
    if after.display_name != before.display_name {
        settings.name = after.display_name.clone();
    }
    if after.tags != before.tags {
        settings.laya_tags = Some(after.tags.join(","));
    }
    // `null` means "no change", so only a present value is compared and written.
    if let Some(smoothing) = &after.smoothing_config {
        if before.smoothing_config.as_ref() != Some(smoothing) {
            settings.laya_smoothing = Some(smoothing.to_string());
        }
    }
}

/// Tip fields exist only when the preset has a tip; otherwise they are ignored.
fn apply_tip(settings: &mut KppSettings, before: &EngineParametersDto, after: &EngineParametersDto, tip_width: Option<u32>) {
    let Some(tip) = settings.tip.as_mut() else {
        return;
    };
    if !near(before.base_size_px, after.base_size_px) {
        set_base_size(tip, after.base_size_px, tip_width);
    }
    if !near(before.softness, after.softness) {
        set_softness(tip, after.softness);
    }
    if !near(before.brush_tip.aspect_ratio, after.brush_tip.aspect_ratio) {
        set_aspect_ratio(tip, after.brush_tip.aspect_ratio);
    }
    if !near(before.brush_tip.angle_radians, after.brush_tip.angle_radians) {
        tip.angle = after.brush_tip.angle_radians;
    }
    if !near(before.spacing_fraction, after.spacing_fraction) {
        tip.spacing = after.spacing_fraction.max(0.0);
    }
}

/// Auto tips store a diameter. Predefined tips store `scale`, and `size = scale * width`,
/// so a predefined tip is only resized when its width is known.
pub(crate) fn set_base_size(tip: &mut Tip, size: f32, tip_width: Option<u32>) {
    let size = size.max(MIN_POSITIVE);
    match &mut tip.shape {
        TipShape::Auto { diameter, .. } => *diameter = size,
        TipShape::Predefined { scale, .. } => {
            if let Some(width) = tip_width.filter(|width| *width > 0) {
                *scale = size / width as f32;
            }
        }
    }
}

/// `softness = 1 - fade`, and both fades are set so the tip stays symmetric.
fn set_softness(tip: &mut Tip, softness: f32) {
    if let TipShape::Auto { hfade, vfade, .. } = &mut tip.shape {
        let fade = 1.0 - softness.clamp(0.0, 1.0);
        *hfade = fade;
        *vfade = fade;
    }
}

fn set_aspect_ratio(tip: &mut Tip, aspect_ratio: f32) {
    if let TipShape::Auto { ratio, .. } = &mut tip.shape {
        *ratio = aspect_ratio.max(MIN_POSITIVE);
    }
}

fn apply_values(settings: &mut KppSettings, before: &EngineParametersDto, after: &EngineParametersDto) {
    if after.is_airbrush_mode != before.is_airbrush_mode {
        settings.airbrush = after.is_airbrush_mode;
    }
    if !near(before.base_opacity, after.base_opacity) {
        option_mut(settings, OptionKind::Opacity).strength = after.base_opacity.clamp(0.0, 1.0);
    }
    if !near(before.base_flow, after.base_flow) {
        option_mut(settings, OptionKind::Flow).strength = after.base_flow.clamp(0.0, 1.0);
    }
    if !near(before.scatter_amplitude, after.scatter_amplitude) {
        // The scatter checkbox is on exactly when the amplitude is positive.
        let scatter = option_mut(settings, OptionKind::Scatter);
        scatter.strength = after.scatter_amplitude.max(0.0);
        scatter.checked = after.scatter_amplitude > 0.0;
    }
    if before.scatter_x != after.scatter_x {
        settings.scatter_axis_x = after.scatter_x;
    }
    if before.scatter_y != after.scatter_y {
        settings.scatter_axis_y = after.scatter_y;
    }
}

/// One dynamics option. Disabling only unchecks it, keeping its sensors. Enabling checks it,
/// turns its curve on and replaces the first sensor (the reverse of how `dynamics` reads it).
fn apply_dynamics(
    settings: &mut KppSettings,
    kind: OptionKind,
    before: Option<&DynamicsDto>,
    after: Option<&DynamicsDto>,
) -> Result<(), String> {
    let Some(after) = after.filter(|dynamics| dynamics.is_enabled) else {
        // Krita has no checkbox for Opacity and Flow (NotCheckable), so they cannot be turned off.
        if before.is_some() && kind.is_checkable() {
            option_mut(settings, kind).checked = false;
        }
        return Ok(());
    };
    if before.is_some_and(|before| same_dynamics(before, after)) {
        return Ok(());
    }
    let sensor_id = sensor_id_for_input(&after.sensor_input)
        .ok_or_else(|| format!("unknown sensor input {:?}", after.sensor_input))?;
    let option = option_mut(settings, kind);
    option.checked = true;
    option.use_curve = true;
    let curve = clamped_curve(&after.curve_points);
    match option.sensors.first_mut() {
        Some(sensor) => {
            sensor.id = sensor_id.to_string();
            sensor.curve = curve;
        }
        None => option.sensors.push(Sensor { id: sensor_id.to_string(), curve, angle_offset_deg: 0.0 }),
    }
    Ok(())
}

/// The option of `kind`, added with defaults when the file does not have it.
pub(crate) fn option_mut(settings: &mut KppSettings, kind: OptionKind) -> &mut CurveOption {
    let index = match settings.options.iter().position(|(candidate, _)| *candidate == kind) {
        Some(index) => index,
        None => {
            settings.options.push((kind, default_option()));
            settings.options.len() - 1
        }
    };
    &mut settings.options[index].1
}

fn default_option() -> CurveOption {
    CurveOption {
        checked: false,
        use_curve: false,
        strength: 1.0,
        mode: 0,
        sensors: vec![Sensor { id: DEFAULT_SENSOR_ID.to_string(), curve: Vec::new(), angle_offset_deg: 0.0 }],
    }
}

fn dynamics_of(params: &EngineParametersDto, kind: OptionKind) -> Option<&DynamicsDto> {
    match kind {
        OptionKind::Size => params.size_dynamics.as_ref(),
        OptionKind::Opacity => params.opacity_dynamics.as_ref(),
        OptionKind::Flow => params.flow_dynamics.as_ref(),
        OptionKind::Scatter => params.scatter_dynamics.as_ref(),
        OptionKind::Rotation => params.angle_dynamics.as_ref(),
        _ => None,
    }
}

fn same_dynamics(before: &DynamicsDto, after: &DynamicsDto) -> bool {
    before.sensor_input == after.sensor_input
        && before.curve_points.len() == after.curve_points.len()
        && before.curve_points.iter().zip(&after.curve_points).all(|(a, b)| near(a.input_value, b.input_value) && near(a.output_value, b.output_value))
}

fn clamped_curve(points: &[CurvePointDto]) -> Vec<CurvePoint> {
    points
        .iter()
        .map(|point| CurvePoint {
            input: point.input_value.clamp(0.0, 1.0),
            output: point.output_value.clamp(0.0, 1.0),
            is_corner: point.is_corner,
        })
        .collect()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= FLOAT_TOLERANCE
}

/// Rejects NaN and infinity in every number the editor sends.
fn ensure_finite_numbers(preset: &PresetDto) -> Result<(), String> {
    let params = &preset.engine_parameters;
    let tip = &params.brush_tip;
    let numbers = [
        ("baseSizePx", params.base_size_px),
        ("spacingFraction", params.spacing_fraction),
        ("softness", params.softness),
        ("baseOpacity", params.base_opacity),
        ("baseFlow", params.base_flow),
        ("scatterAmplitude", params.scatter_amplitude),
        ("brushTip.diameter", tip.diameter),
        ("brushTip.hardness", tip.hardness),
        ("brushTip.aspectRatio", tip.aspect_ratio),
        ("brushTip.angleRadians", tip.angle_radians),
    ];
    for (name, value) in numbers {
        ensure_finite(name, value)?;
    }
    for dynamics in DYNAMICS_OPTIONS.iter().filter_map(|kind| dynamics_of(params, *kind)) {
        for point in &dynamics.curve_points {
            ensure_finite("curvePoints", point.input_value)?;
            ensure_finite("curvePoints", point.output_value)?;
        }
    }
    Ok(())
}

fn ensure_finite(name: &str, value: f32) -> Result<(), String> {
    if value.is_finite() { Ok(()) } else { Err(format!("{name} must be a finite number")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset_store::test_support::TestDir;
    use serde_json::Value;
    use sketch_core::brush::kpp::{CurvePoint, KppDocument};
    use std::fs;

    type Edit = fn(&mut PresetDto);

    fn resource_presets() -> Vec<(String, Vec<u8>)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/presets");
        let mut presets: Vec<(String, Vec<u8>)> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "kpp"))
            .map(|path| (path.file_name().unwrap().to_string_lossy().into_owned(), fs::read(&path).unwrap()))
            .collect();
        presets.sort();
        assert!(!presets.is_empty());
        presets
    }

    fn write_preset(dir: &Path, id: &str, bytes: &[u8]) {
        fs::write(dir.join(id), bytes).unwrap();
    }

    fn settings_of(dir: &Path, id: &str) -> KppSettings {
        preset_store::load(dir, id).unwrap().settings().unwrap()
    }

    fn current_dto(dir: &Path, id: &str) -> PresetDto {
        let json = serde_json::to_string(&preset_dto(id, &settings_of(dir, id), Vec::new(), None)).unwrap();
        serde_json::from_str(&json).unwrap()
    }

    fn to_json<T: serde::Serialize>(value: &T) -> Value {
        serde_json::to_value(value).unwrap()
    }

    /// Dotted paths of every leaf that differs between two JSON values.
    fn changed_paths(before: &Value, after: &Value) -> Vec<String> {
        let mut paths = Vec::new();
        collect_changed(before, after, "", &mut paths);
        paths.sort();
        paths
    }

    /// The value at a dotted path such as `engineParameters.baseOpacity`.
    fn value_at<'a>(json: &'a Value, path: &str) -> &'a Value {
        path.split('.').fold(json, |node, key| &node[key])
    }

    fn collect_changed(before: &Value, after: &Value, prefix: &str, paths: &mut Vec<String>) {
        match (before, after) {
            (Value::Object(left), Value::Object(right)) => {
                for key in left.keys() {
                    let child = if prefix.is_empty() { key.clone() } else { format!("{prefix}.{key}") };
                    collect_changed(&left[key], right.get(key).unwrap_or(&Value::Null), &child, paths);
                }
            }
            _ if before != after => paths.push(prefix.to_string()),
            _ => {}
        }
    }

    fn dynamics(sensor_input: &str, curve: &[(f32, f32)]) -> DynamicsDto {
        DynamicsDto {
            sensor_input: sensor_input.to_string(),
            curve_points: curve.iter().map(|&(input_value, output_value)| CurvePointDto { input_value, output_value, is_corner: false }).collect(),
            is_enabled: true,
        }
    }

    fn auto_settings(tip: Option<Tip>) -> KppSettings {
        KppSettings {
            name: "Test".into(),
            paintop_id: "paintbrush".into(),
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

    fn auto_tip() -> Tip {
        Tip { shape: TipShape::Auto { diameter: 10.0, ratio: 1.0, hfade: 1.0, vfade: 1.0, mask_id: "default".into(), shape_type: "circle".into(), antialias: true, spikes: 2.0 }, spacing: 0.1, auto_spacing: false, angle: 0.0, density: 1.0, randomness: 0.0 }
    }

    fn incoming_of(settings: &KppSettings) -> PresetDto {
        let json = serde_json::to_string(&preset_dto("p.kpp", settings, Vec::new(), None)).unwrap();
        serde_json::from_str(&json).unwrap()
    }

    /// Every resource preset: edit one DTO field, write it, and check which settings changed.
    /// `edited_path` must hold the edited value after the write; `expected_paths` lists every
    /// DTO leaf that changes, including derived ones (sorted).
    fn check_single_edit(name: &str, edit: Edit, edited_path: &str, expected_paths: &[&str]) {
        for (id, bytes) in resource_presets() {
            let presets = TestDir::new(&format!("{name}_{id}"));
            let brushes = TestDir::new(&format!("{name}_brushes"));
            write_preset(presets.path(), &id, &bytes);
            let before = current_dto(presets.path(), &id);
            let mut incoming = current_dto(presets.path(), &id);
            edit(&mut incoming);
            overwrite_preset(presets.path(), brushes.path(), &incoming, &PresetEdits::default()).unwrap();
            let after = current_dto(presets.path(), &id);
            assert_eq!(changed_paths(&to_json(&before), &to_json(&after)), expected_paths, "{name} on {id}");
            assert_eq!(value_at(&to_json(&after), edited_path), value_at(&to_json(&incoming), edited_path), "{name} on {id}");
        }
    }

    #[test]
    fn dto_round_trip_then_overwrite_keeps_bytes_identical() {
        for (id, bytes) in resource_presets() {
            let presets = TestDir::new(&format!("roundtrip_{id}"));
            let brushes = TestDir::new("roundtrip_brushes");
            write_preset(presets.path(), &id, &bytes);
            let json = serde_json::to_string(&preset_dto(&id, &settings_of(presets.path(), &id), Vec::new(), None)).unwrap();
            let round_tripped: PresetDto = serde_json::from_str(&json).unwrap();
            overwrite_preset(presets.path(), brushes.path(), &round_tripped, &PresetEdits::default()).unwrap();
            assert_eq!(fs::read(presets.path().join(&id)).unwrap(), bytes, "{id}");
        }
    }

    #[test]
    fn display_name_changes_only_the_name() {
        check_single_edit("name", |dto| dto.display_name = "Renamed Brush".into(), "displayName", &["displayName"]);
    }

    #[test]
    fn tags_change_only_the_tags() {
        check_single_edit("tags", |dto| dto.tags = vec!["Changed".into(), "Two".into()], "tags", &["tags"]);
    }

    #[test]
    fn base_size_changes_only_the_diameter() {
        check_single_edit(
            "size",
            |dto| dto.engine_parameters.base_size_px = 30.0,
            "engineParameters.baseSizePx",
            &["engineParameters.baseSizePx", "engineParameters.brushTip.diameter"],
        );
    }

    #[test]
    fn softness_changes_only_the_fade_and_hardness() {
        check_single_edit(
            "softness",
            |dto| dto.engine_parameters.softness = 0.5,
            "engineParameters.softness",
            &["engineParameters.brushTip.hardness", "engineParameters.softness"],
        );
    }

    #[test]
    fn tip_fields_change_only_their_own_setting() {
        check_single_edit("aspect", |dto| dto.engine_parameters.brush_tip.aspect_ratio = 0.5, "engineParameters.brushTip.aspectRatio", &["engineParameters.brushTip.aspectRatio"]);
        check_single_edit("angle", |dto| dto.engine_parameters.brush_tip.angle_radians = 0.5, "engineParameters.brushTip.angleRadians", &["engineParameters.brushTip.angleRadians"]);
        check_single_edit("spacing", |dto| dto.engine_parameters.spacing_fraction = 0.5, "engineParameters.spacingFraction", &["engineParameters.spacingFraction"]);
    }

    #[test]
    fn option_values_change_only_their_own_setting() {
        check_single_edit("opacity", |dto| dto.engine_parameters.base_opacity = 0.5, "engineParameters.baseOpacity", &["engineParameters.baseOpacity"]);
        check_single_edit("flow", |dto| dto.engine_parameters.base_flow = 0.5, "engineParameters.baseFlow", &["engineParameters.baseFlow"]);
        check_single_edit("scatter", |dto| dto.engine_parameters.scatter_amplitude = 0.25, "engineParameters.scatterAmplitude", &["engineParameters.scatterAmplitude"]);
        check_single_edit("airbrush", |dto| dto.engine_parameters.is_airbrush_mode = !dto.engine_parameters.is_airbrush_mode, "engineParameters.isAirbrushMode", &["engineParameters.isAirbrushMode"]);
        check_single_edit("scatter x", |dto| dto.engine_parameters.scatter_x = !dto.engine_parameters.scatter_x, "engineParameters.scatterX", &["engineParameters.scatterX"]);
        check_single_edit("scatter y", |dto| dto.engine_parameters.scatter_y = !dto.engine_parameters.scatter_y, "engineParameters.scatterY", &["engineParameters.scatterY"]);
    }

    #[test]
    fn smoothing_null_is_no_change_and_a_value_is_written() {
        let presets = TestDir::new("smoothing");
        let brushes = TestDir::new("smoothing_brushes");
        let (id, bytes) = resource_presets().remove(0);
        write_preset(presets.path(), &id, &bytes);
        let mut incoming = current_dto(presets.path(), &id);
        incoming.smoothing_config = None;
        overwrite_preset(presets.path(), brushes.path(), &incoming, &PresetEdits::default()).unwrap();
        assert_eq!(fs::read(presets.path().join(&id)).unwrap(), bytes);

        incoming.smoothing_config = Some(serde_json::json!({"mode": "streamline", "amount": 0.4}));
        overwrite_preset(presets.path(), brushes.path(), &incoming, &PresetEdits::default()).unwrap();
        let smoothing = settings_of(presets.path(), &id).laya_smoothing.unwrap();
        assert_eq!(serde_json::from_str::<Value>(&smoothing).unwrap(), incoming.smoothing_config.unwrap());
    }

    #[test]
    fn disabling_each_dynamics_only_unchecks_it_and_keeps_sensors() {
        type Disable = fn(&mut PresetDto);
        let cases: [(OptionKind, &str, Disable); 3] = [
            (OptionKind::Size, "engineParameters.sizeDynamics", |dto| dto.engine_parameters.size_dynamics = None),
            (OptionKind::Opacity, "engineParameters.opacityDynamics", |dto| dto.engine_parameters.opacity_dynamics = None),
            (OptionKind::Flow, "engineParameters.flowDynamics", |dto| dto.engine_parameters.flow_dynamics = None),
        ];
        for (id, bytes) in resource_presets() {
            for (kind, path, disable) in cases {
                if !kind.is_checkable() {
                    continue;
                }
                let presets = TestDir::new(&format!("disable_{kind:?}_{id}"));
                let brushes = TestDir::new("disable_brushes");
                write_preset(presets.path(), &id, &bytes);
                let before = settings_of(presets.path(), &id);
                let Some(option_before) = before.option(kind).filter(|option| option.checked && option.use_curve).cloned() else {
                    continue;
                };
                let before_dto = current_dto(presets.path(), &id);
                let mut incoming = current_dto(presets.path(), &id);
                disable(&mut incoming);
                overwrite_preset(presets.path(), brushes.path(), &incoming, &PresetEdits::default()).unwrap();
                let after = settings_of(presets.path(), &id);
                let option_after = after.option(kind).unwrap();
                assert!(!option_after.checked, "{id} {kind:?}");
                assert_eq!(option_after.sensors, option_before.sensors, "{id} {kind:?}");
                let after_dto = current_dto(presets.path(), &id);
                assert_eq!(changed_paths(&to_json(&before_dto), &to_json(&after_dto)), [path], "{id} {kind:?}");
            }
        }
    }

    #[test]
    fn opacity_and_flow_stay_on_when_disabled_in_the_dto() {
        for (id, bytes) in resource_presets() {
            for kind in [OptionKind::Opacity, OptionKind::Flow] {
                let presets = TestDir::new(&format!("stay_on_{kind:?}_{id}"));
                let brushes = TestDir::new("stay_on_brushes");
                write_preset(presets.path(), &id, &bytes);
                let mut incoming = current_dto(presets.path(), &id);
                match kind {
                    OptionKind::Opacity => incoming.engine_parameters.opacity_dynamics = None,
                    _ => incoming.engine_parameters.flow_dynamics = None,
                }
                overwrite_preset(presets.path(), brushes.path(), &incoming, &PresetEdits::default()).unwrap();
                let after = settings_of(presets.path(), &id);
                if let Some(option) = after.option(kind) {
                    assert!(option.checked, "{id} {kind:?} must stay on");
                }
            }
        }
    }

    #[test]
    fn editing_dynamics_replaces_first_sensor_and_curve() {
        for (id, bytes) in resource_presets() {
            let presets = TestDir::new(&format!("edit_dynamics_{id}"));
            let brushes = TestDir::new("edit_dynamics_brushes");
            write_preset(presets.path(), &id, &bytes);
            let mut incoming = current_dto(presets.path(), &id);
            incoming.engine_parameters.size_dynamics = Some(dynamics("tiltX", &[(0.0, 0.2), (0.5, 0.8), (1.0, 1.0)]));
            overwrite_preset(presets.path(), brushes.path(), &incoming, &PresetEdits::default()).unwrap();
            let after = settings_of(presets.path(), &id);
            let option = after.option(OptionKind::Size).unwrap();
            assert!(option.checked && option.use_curve, "{id}");
            assert_eq!(option.sensors[0], Sensor { id: "xtilt".into(), curve: vec![CurvePoint::new(0.0, 0.2), CurvePoint::new(0.5, 0.8), CurvePoint::new(1.0, 1.0)], angle_offset_deg: 0.0 }, "{id}");
            assert_eq!(current_dto(presets.path(), &id).engine_parameters.size_dynamics, incoming.engine_parameters.size_dynamics, "{id}");
        }
    }

    #[test]
    fn editing_dynamics_keeps_other_sensors() {
        let mut settings = auto_settings(Some(auto_tip()));
        settings.options = vec![(
            OptionKind::Size,
            CurveOption {
                checked: true,
                use_curve: true,
                strength: 1.0,
                mode: 0,
                sensors: vec![
                    Sensor { id: "pressure".into(), curve: vec![CurvePoint::new(0.0, 0.1), CurvePoint::new(1.0, 1.0)], angle_offset_deg: 0.0 },
                    Sensor { id: "speed".into(), curve: vec![CurvePoint::new(0.0, 0.5), CurvePoint::new(1.0, 0.5)], angle_offset_deg: 0.0 },
                ],
            },
        )];
        let mut incoming = incoming_of(&settings);
        incoming.engine_parameters.size_dynamics = Some(dynamics("random", &[(0.0, 0.0), (1.0, 1.0)]));
        let edited = apply_dto(&settings, &incoming, None).unwrap();
        let option = edited.option(OptionKind::Size).unwrap();
        assert_eq!(option.sensors[0], Sensor { id: "fuzzy".into(), curve: vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)], angle_offset_deg: 0.0 });
        assert_eq!(option.sensors[1], Sensor { id: "speed".into(), curve: vec![CurvePoint::new(0.0, 0.5), CurvePoint::new(1.0, 0.5)], angle_offset_deg: 0.0 });
    }

    #[test]
    fn enabling_missing_dynamics_adds_the_option() {
        let settings = auto_settings(Some(auto_tip()));
        let mut incoming = incoming_of(&settings);
        incoming.engine_parameters.opacity_dynamics = Some(dynamics("speed", &[(0.0, 0.0), (1.0, 1.0)]));
        let edited = apply_dto(&settings, &incoming, None).unwrap();
        let option = edited.option(OptionKind::Opacity).unwrap();
        assert!(option.checked && option.use_curve);
        assert_eq!(option.strength, 1.0);
        assert_eq!(option.sensors, vec![Sensor { id: "speed".into(), curve: vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)], angle_offset_deg: 0.0 }]);
    }

    #[test]
    fn unknown_sensor_input_is_an_error_when_enabled() {
        let settings = auto_settings(Some(auto_tip()));
        let mut incoming = incoming_of(&settings);
        incoming.engine_parameters.size_dynamics = Some(dynamics("bogus", &[]));
        assert!(apply_dto(&settings, &incoming, None).is_err());
        incoming.engine_parameters.size_dynamics = Some(DynamicsDto { is_enabled: false, ..dynamics("bogus", &[]) });
        assert_eq!(apply_dto(&settings, &incoming, None).unwrap(), settings);
    }

    #[test]
    fn changed_values_are_clamped() {
        let settings = auto_settings(Some(auto_tip()));
        let mut incoming = incoming_of(&settings);
        incoming.engine_parameters.base_size_px = -5.0;
        incoming.engine_parameters.spacing_fraction = -1.0;
        incoming.engine_parameters.base_opacity = 3.0;
        incoming.engine_parameters.base_flow = -0.5;
        incoming.engine_parameters.softness = 2.0;
        incoming.engine_parameters.size_dynamics = Some(dynamics("pressure", &[(-1.0, 4.0)]));
        let edited = apply_dto(&settings, &incoming, None).unwrap();
        let tip = edited.tip.as_ref().unwrap();
        assert!(matches!(tip.shape, TipShape::Auto { diameter, hfade, .. } if diameter == MIN_POSITIVE && hfade == 0.0));
        assert_eq!(tip.spacing, 0.0);
        assert_eq!(edited.option(OptionKind::Opacity).unwrap().strength, 1.0);
        assert_eq!(edited.option(OptionKind::Flow).unwrap().strength, 0.0);
        assert_eq!(edited.option(OptionKind::Size).unwrap().sensors[0].curve, vec![CurvePoint::new(0.0, 1.0)]);
    }

    #[test]
    fn non_finite_numbers_are_rejected() {
        let settings = auto_settings(Some(auto_tip()));
        let mut incoming = incoming_of(&settings);
        incoming.engine_parameters.base_opacity = f32::NAN;
        assert!(apply_dto(&settings, &incoming, None).is_err());
        incoming.engine_parameters.base_opacity = 1.0;
        incoming.engine_parameters.size_dynamics = Some(dynamics("pressure", &[(0.0, f32::INFINITY)]));
        assert!(apply_dto(&settings, &incoming, None).is_err());
    }

    #[test]
    fn differences_below_tolerance_are_no_change() {
        let mut settings = auto_settings(Some(auto_tip()));
        settings.airbrush = false;
        let mut incoming = incoming_of(&settings);
        incoming.engine_parameters.base_opacity += 1e-6;
        incoming.engine_parameters.spacing_fraction += 1e-6;
        assert_eq!(apply_dto(&settings, &incoming, None).unwrap(), settings);
    }

    #[test]
    fn predefined_tip_size_needs_a_known_width() {
        let mut settings = auto_settings(Some(Tip {
            shape: TipShape::Predefined { brush_type: "img".into(), filename: "chalk.png".into(), scale: 0.5, image: Default::default() },
            spacing: 0.2,
            auto_spacing: false, angle: 0.0, density: 1.0, randomness: 0.0,
        }));
        let mut incoming = incoming_of(&settings);
        incoming.engine_parameters.base_size_px = 30.0;
        incoming.engine_parameters.softness = 0.9;
        let known = apply_dto(&settings, &incoming, Some(40)).unwrap();
        assert!(matches!(known.tip.as_ref().unwrap().shape, TipShape::Predefined { scale, .. } if (scale - 0.75).abs() < 1e-6));
        let unknown = apply_dto(&settings, &incoming, None).unwrap();
        assert_eq!(unknown, settings);
        settings.tip = None;
        assert_eq!(apply_dto(&settings, &incoming, Some(40)).unwrap(), settings);
    }

    #[test]
    fn file_stem_keeps_safe_characters_and_defaults_to_brush() {
        assert_eq!(file_stem_for("Ink Pen-2_b"), "Ink Pen-2_b");
        assert_eq!(file_stem_for("  My/Pen!  "), "My_Pen_");
        assert_eq!(file_stem_for("../x.kpp"), "___x_kpp");
        assert_eq!(file_stem_for("   "), "brush");
        assert_eq!(file_stem_for(""), "brush");
    }

    #[test]
    fn save_new_leaves_the_source_untouched() {
        let (id, bytes) = resource_presets().remove(0);
        let presets = TestDir::new("save_new_source");
        let brushes = TestDir::new("save_new_brushes");
        write_preset(presets.path(), &id, &bytes);
        let mut incoming = current_dto(presets.path(), &id);
        incoming.display_name = "My/Pen".into();
        incoming.engine_parameters.base_opacity = 0.5;
        let new_id = save_new_preset(presets.path(), brushes.path(), &id, &incoming, &PresetEdits::default()).unwrap();
        assert_eq!(new_id, "My_Pen.kpp");
        assert_eq!(fs::read(presets.path().join(&id)).unwrap(), bytes);
        let copy = current_dto(presets.path(), &new_id);
        assert_eq!(copy.display_name, "My/Pen");
        assert_eq!(copy.engine_parameters.base_opacity, 0.5);
        assert_eq!(save_new_preset(presets.path(), brushes.path(), &id, &incoming, &PresetEdits::default()).unwrap(), "My_Pen-1.kpp");
    }

    #[test]
    fn overwrite_of_a_missing_preset_fails_without_writing() {
        let presets = TestDir::new("missing_preset");
        let brushes = TestDir::new("missing_brushes");
        let (_, bytes) = resource_presets().remove(0);
        let incoming = incoming_of(&KppDocument::parse(&bytes).unwrap().settings().unwrap());
        assert!(overwrite_preset(presets.path(), brushes.path(), &incoming, &PresetEdits::default()).is_err());
        assert!(fs::read_dir(presets.path()).unwrap().next().is_none());
    }
}
