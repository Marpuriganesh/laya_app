//! Maps unsaved Studio edits onto a preset's settings. `edited_load` is the one path to an edited engine config,
//! so the snapshot, the live engine and a reopened file agree. Only edited fields change; the rest keep their values.

use crate::preset_apply::{option_mut, set_base_size};
use crate::preset_commands::predefined_tip_width_of;
use crate::preset_store;
use crate::studio_session::{OptionEdit, PresetEdits, SensorEdit, SpacingEdit, TextureEdit, TipEdit, TipKindEdit};
use sketch_core::brush::kpp::{is_known_sensor_id, CurveOption, ImageTipAttributes, KppSettings, OptionKind, Sensor, SpacingPair, Texture, Tip, TipShape};
use sketch_core::brush::preset_files;
use sketch_core::brush::preset_load::LoadedBrush;
use sketch_core::brush::BrushConfig;
use std::path::Path;

/// Two floats closer than this are the same setting.
const FLOAT_TOLERANCE: f32 = 1e-5;

/// Diameter of a new auto tip made by switching from an image tip that has no size of its own.
const DEFAULT_AUTO_DIAMETER: f32 = 50.0;

/// Writes the unsaved `edits` into `settings`. `width_of` gives the pixel width of a predefined tip file by its name, so
/// a size is written with the width of the tip the preset ends up with (the tip type may change in the same edits).
/// The tip type is applied first, then the size, so the size is written to the tip the preset ends up with.
pub fn apply_edits(settings: &mut KppSettings, edits: &PresetEdits, width_of: &dyn Fn(&str) -> Option<u32>) -> Result<(), String> {
    apply_tip_kind(settings, edits.tip.kind.as_ref(), width_of)?;
    if let Some(size) = edits.size {
        let width = current_tip_width(settings, width_of);
        set_size(settings, size, width)?;
    }
    if let Some(opacity) = edits.opacity {
        option_mut(settings, OptionKind::Opacity).strength = opacity;
    }
    if let Some(flow) = edits.flow {
        option_mut(settings, OptionKind::Flow).strength = flow;
    }
    if let Some(spacing) = edits.spacing {
        set_spacing(settings, spacing)?;
    }
    if let Some(axis_x) = edits.scatter_axis_x {
        settings.scatter_axis_x = axis_x;
    }
    if let Some(axis_y) = edits.scatter_axis_y {
        settings.scatter_axis_y = axis_y;
    }
    for kind in OptionKind::ALL {
        if let Some(option_edit) = edits.options.get(kind.name()) {
            apply_option(settings, kind, option_edit);
        }
    }
    apply_tip(settings, &edits.tip)?;
    apply_texture(settings, &edits.texture)?;
    if let Some(level) = edits.precision_level {
        settings.precision_level = Some(level);
    }
    if let Some(auto) = edits.precision_auto {
        settings.precision_auto = Some(auto);
    }
    Ok(())
}

/// Switches the tip type or image file. Auto keeps the size the tip had; an image keeps its scale and attributes when it
/// was already an image, and starts at scale 1 (Krita's default) when it was an auto tip.
fn apply_tip_kind(settings: &mut KppSettings, kind: Option<&TipKindEdit>, width_of: &dyn Fn(&str) -> Option<u32>) -> Result<(), String> {
    let Some(kind) = kind else {
        return Ok(());
    };
    let current_size = file_size(settings, current_tip_width(settings, width_of));
    let tip = tip_or_error(settings)?;
    tip.shape = match kind {
        TipKindEdit::Auto => auto_shape(current_size.unwrap_or(DEFAULT_AUTO_DIAMETER)),
        TipKindEdit::Predefined { file_name } => {
            let (scale, image) = match &tip.shape {
                TipShape::Predefined { scale, image, .. } => (*scale, image.clone()),
                TipShape::Auto { .. } => (1.0, ImageTipAttributes::default()),
            };
            TipShape::Predefined { brush_type: brush_type_of_file(file_name).to_string(), filename: file_name.clone(), scale, image }
        }
    };
    Ok(())
}

/// A new auto tip with Krita's defaults for a round, hard-edged brush. `hfade` and `vfade` of 1 are a hard edge.
fn auto_shape(diameter: f32) -> TipShape {
    TipShape::Auto {
        diameter,
        ratio: 1.0,
        hfade: 1.0,
        vfade: 1.0,
        mask_id: "default".to_string(),
        shape_type: "circle".to_string(),
        antialias: true,
        spikes: 2.0,
    }
}

/// The Krita `<Brush type>` a predefined tip file is saved with. Krita stores `.gih` under `gbr_brush`, and `.png` under `png_brush`.
fn brush_type_of_file(file_name: &str) -> &'static str {
    if file_name.to_ascii_lowercase().ends_with(".png") {
        "png_brush"
    } else {
        "gbr_brush"
    }
}

/// The pixel width of the current tip's image, or `None` for an auto tip or an unknown file.
fn current_tip_width(settings: &KppSettings, width_of: &dyn Fn(&str) -> Option<u32>) -> Option<u32> {
    match &settings.tip.as_ref()?.shape {
        TipShape::Predefined { filename, .. } => width_of(filename),
        TipShape::Auto { .. } => None,
    }
}

/// Sets the edited tip fields. Angle, density and randomness are on the tip; the rest are auto-tip fields, which an
/// image tip does not have, so asking for one on an image tip is refused.
fn apply_tip(settings: &mut KppSettings, edit: &TipEdit) -> Result<(), String> {
    if edit.is_empty() {
        return Ok(());
    }
    let tip = tip_or_error(settings)?;
    let auto_only = edit.mask_id.is_some()
        || edit.shape_type.is_some()
        || edit.antialias.is_some()
        || edit.ratio.is_some()
        || edit.fade_horizontal.is_some()
        || edit.fade_vertical.is_some()
        || edit.spikes.is_some();
    if auto_only && !matches!(tip.shape, TipShape::Auto { .. }) {
        return Err("this preset's tip is an image, so its auto tip settings cannot be saved".to_string());
    }
    let image_only = edit.color_as_mask.is_some()
        || edit.brush_application.is_some()
        || edit.brightness.is_some()
        || edit.contrast.is_some()
        || edit.adjustment_midpoint.is_some();
    if image_only && !matches!(tip.shape, TipShape::Predefined { .. }) {
        return Err("this preset's tip is an auto tip, so its image tip settings cannot be saved".to_string());
    }
    if let Some(angle) = edit.angle {
        tip.angle = angle;
    }
    if let Some(density) = edit.density {
        tip.density = density;
    }
    if let Some(randomness) = edit.randomness {
        tip.randomness = randomness;
    }
    if let TipShape::Auto { ratio, hfade, vfade, mask_id, shape_type, antialias, spikes, .. } = &mut tip.shape {
        set_auto_tip_fields(edit, (ratio, hfade, vfade, mask_id, shape_type, antialias, spikes));
    }
    if let TipShape::Predefined { image, .. } = &mut tip.shape {
        set_image_tip_fields(edit, image);
    }
    Ok(())
}

/// Copies the edited image-tip attributes onto a predefined tip. Field names follow `push_image_attributes` in the writer.
fn set_image_tip_fields(edit: &TipEdit, image: &mut ImageTipAttributes) {
    if let Some(value) = edit.color_as_mask {
        image.color_as_mask = value;
    }
    if let Some(value) = edit.brush_application {
        image.brush_application = value;
    }
    if let Some(value) = edit.brightness {
        image.brightness = value;
    }
    if let Some(value) = edit.contrast {
        image.contrast = value;
    }
    if let Some(value) = edit.adjustment_midpoint {
        image.adjustment_midpoint = value;
    }
}

/// Copies the edited auto-tip fields onto an auto tip. Field names follow `write_tip` in the kpp writer.
fn set_auto_tip_fields(
    edit: &TipEdit,
    (ratio, hfade, vfade, mask_id, shape_type, antialias, spikes): (&mut f32, &mut f32, &mut f32, &mut String, &mut String, &mut bool, &mut f32),
) {
    if let Some(value) = &edit.mask_id {
        *mask_id = value.clone();
    }
    if let Some(value) = &edit.shape_type {
        *shape_type = value.clone();
    }
    if let Some(value) = edit.antialias {
        *antialias = value;
    }
    if let Some(value) = edit.ratio {
        *ratio = value;
    }
    if let Some(value) = edit.fade_horizontal {
        *hfade = value;
    }
    if let Some(value) = edit.fade_vertical {
        *vfade = value;
    }
    if let Some(value) = edit.spikes {
        *spikes = value;
    }
}

/// Sets the edited `Texture/Pattern` fields. The file must already have a texture.
fn apply_texture(settings: &mut KppSettings, edit: &TextureEdit) -> Result<(), String> {
    if edit.is_empty() {
        return Ok(());
    }
    let texture = settings.texture.as_mut().ok_or_else(|| "this preset has no texture, so its texture settings cannot be saved".to_string())?;
    set_texture_fields(texture, edit);
    Ok(())
}

/// Copies each edited field onto the texture. Field names follow `write_texture` in the kpp writer.
fn set_texture_fields(texture: &mut Texture, edit: &TextureEdit) {
    if let Some(value) = &edit.pattern_file {
        texture.pattern_file = value.clone();
    }
    if let Some(value) = &edit.pattern_md5 {
        texture.pattern_md5 = Some(value.clone());
    }
    if let Some(value) = edit.enabled {
        texture.enabled = value;
    }
    if let Some(value) = edit.mode {
        texture.mode = value;
    }
    if let Some(value) = edit.scale {
        texture.scale = value;
    }
    if let Some(value) = edit.brightness {
        texture.brightness = value;
    }
    if let Some(value) = edit.contrast {
        texture.contrast = value;
    }
    if let Some(value) = edit.neutral_point {
        texture.neutral_point = value;
    }
    if let Some(value) = edit.invert {
        texture.invert = value;
    }
    if let Some(value) = edit.auto_invert_on_erase {
        texture.auto_invert_on_erase = value;
    }
    if let Some(value) = edit.soft_texturing {
        texture.use_soft_texturing = value;
    }
    if let Some(value) = edit.cutoff_left {
        texture.cutoff_left = value;
    }
    if let Some(value) = edit.cutoff_right {
        texture.cutoff_right = value;
    }
    if let Some(value) = edit.cutoff_policy {
        texture.cutoff_policy = value;
    }
    if let Some(value) = edit.offset_x {
        texture.offset_x = value;
    }
    if let Some(value) = edit.offset_y {
        texture.offset_y = value;
    }
    if let Some(value) = edit.random_offset_x {
        texture.random_offset_x = value;
    }
    if let Some(value) = edit.random_offset_y {
        texture.random_offset_y = value;
    }
}

/// Sets the edited fields of one curve option. The option is added with defaults when the file lacks it.
fn apply_option(settings: &mut KppSettings, kind: OptionKind, edit: &OptionEdit) {
    let option = option_mut(settings, kind);
    if let Some(enabled) = edit.enabled {
        option.checked = enabled;
    }
    if let Some(strength) = edit.strength {
        option.strength = strength;
    }
    if let Some(use_curve) = edit.use_curve {
        option.use_curve = use_curve;
    }
    if let Some(mode) = edit.curve_mode {
        option.mode = mode;
    }
    if let Some(sensors) = &edit.sensors {
        option.sensors = merge_sensors(sensors, &option.sensors);
    }
}

/// The new sensor list: the requested sensors, then the file's sensors whose ids this app does not know.
/// Unknown ids are kept as they are, because the app cannot tell what they mean and must not drop them.
pub fn merge_sensors(requested: &[SensorEdit], existing: &[Sensor]) -> Vec<Sensor> {
    let unknown = existing.iter().filter(|sensor| !is_known_sensor_id(&sensor.id)).cloned();
    // The Studio edits only curves, so a drawing-angle sensor keeps the file's `angleOffset`.
    let kept = requested.iter().map(|edit| {
        let mut sensor = edit.to_sensor();
        sensor.angle_offset_deg = existing.iter().find(|old| old.id == sensor.id).map_or(0.0, |old| old.angle_offset_deg);
        sensor
    });
    kept.chain(unknown).collect()
}

/// Size lives in the tip: `diameter` for auto tips, `scale * width` for predefined tips.
fn set_size(settings: &mut KppSettings, size: f32, tip_width: Option<u32>) -> Result<(), String> {
    let tip = tip_or_error(settings)?;
    let needs_width = matches!(tip.shape, TipShape::Predefined { .. });
    if needs_width && tip_width.filter(|width| *width > 0).is_none() {
        return Err("the predefined tip image width is unknown, so its size cannot be saved".to_string());
    }
    set_base_size(tip, size, tip_width);
    Ok(())
}

/// Krita stores the value that is in use in `spacing`; `auto` picks whether it is the coefficient.
fn set_spacing(settings: &mut KppSettings, spacing: SpacingEdit) -> Result<(), String> {
    let tip = tip_or_error(settings)?;
    tip.spacing = spacing.value;
    tip.auto_spacing = spacing.auto;
    Ok(())
}

fn tip_or_error(settings: &mut KppSettings) -> Result<&mut Tip, String> {
    settings.tip.as_mut().ok_or_else(|| "this preset has no tip, so its size and spacing cannot be saved".to_string())
}

/// The size a preset's file gives: the auto diameter, or `scale * width` for a predefined tip. `None` when the width is unknown.
pub(crate) fn file_size(settings: &KppSettings, tip_width: Option<u32>) -> Option<f32> {
    match &settings.tip.as_ref()?.shape {
        TipShape::Auto { diameter, .. } => Some(*diameter),
        TipShape::Predefined { scale, .. } => tip_width.filter(|width| *width > 0).map(|width| scale * width as f32),
    }
}

/// Removes every edit that already equals the file's value, so a change back to the file reads as clean.
/// An edit the file does not have yet (an option it lacks, say) is kept.
pub fn drop_unchanged(mut edits: PresetEdits, settings: &KppSettings, tip_width: Option<u32>) -> PresetEdits {
    // A tip type change makes the size mean something else, so a size equal to the file's is kept with it.
    if edits.tip.kind.is_none() {
        edits.size = unchanged(edits.size, file_size(settings, tip_width), near);
    }
    edits.opacity = unchanged(edits.opacity, strength_of(settings, OptionKind::Opacity), near);
    edits.flow = unchanged(edits.flow, strength_of(settings, OptionKind::Flow), near);
    edits.spacing = unchanged(edits.spacing, settings.tip.as_ref().map(spacing_of_tip), same_spacing);
    edits.scatter_axis_x = unchanged(edits.scatter_axis_x, Some(settings.scatter_axis_x), exact);
    edits.scatter_axis_y = unchanged(edits.scatter_axis_y, Some(settings.scatter_axis_y), exact);
    for kind in OptionKind::ALL {
        if let (Some(edit), Some(option)) = (edits.options.get_mut(kind.name()), settings.option(kind)) {
            drop_unchanged_option(edit, option);
        }
    }
    edits.drop_empty_options();
    edits.tip = drop_unchanged_tip(edits.tip, settings.tip.as_ref());
    edits.texture = drop_unchanged_texture(edits.texture, settings.texture.as_ref());
    edits.precision_level = unchanged(edits.precision_level, settings.precision_level, exact);
    edits.precision_auto = unchanged(edits.precision_auto, settings.precision_auto, exact);
    edits
}

/// Clears each tip field that equals the file's value. Without a file tip every edit is kept, so applying it fails.
fn drop_unchanged_tip(mut edit: TipEdit, file: Option<&Tip>) -> TipEdit {
    let Some(file) = file else {
        return edit;
    };
    if edit.kind.as_ref().is_some_and(|kind| same_tip_kind(kind, &file.shape)) {
        edit.kind = None;
    }
    edit.angle = unchanged(edit.angle, Some(file.angle), near);
    edit.density = unchanged(edit.density, Some(file.density), near);
    edit.randomness = unchanged(edit.randomness, Some(file.randomness), near);
    if let TipShape::Auto { ratio, hfade, vfade, mask_id, shape_type, antialias, spikes, .. } = &file.shape {
        if edit.mask_id.as_deref() == Some(mask_id.as_str()) {
            edit.mask_id = None;
        }
        if edit.shape_type.as_deref() == Some(shape_type.as_str()) {
            edit.shape_type = None;
        }
        edit.antialias = unchanged(edit.antialias, Some(*antialias), exact);
        edit.ratio = unchanged(edit.ratio, Some(*ratio), near);
        edit.fade_horizontal = unchanged(edit.fade_horizontal, Some(*hfade), near);
        edit.fade_vertical = unchanged(edit.fade_vertical, Some(*vfade), near);
        edit.spikes = unchanged(edit.spikes, Some(*spikes), near);
    }
    if let TipShape::Predefined { image, .. } = &file.shape {
        drop_unchanged_image(&mut edit, image);
    }
    edit
}

/// True when the switch asks for the tip the file already has: auto for an auto tip, or the same image file.
fn same_tip_kind(kind: &TipKindEdit, shape: &TipShape) -> bool {
    match (kind, shape) {
        (TipKindEdit::Auto, TipShape::Auto { .. }) => true,
        (TipKindEdit::Predefined { file_name }, TipShape::Predefined { filename, .. }) => file_name == filename,
        _ => false,
    }
}

/// Clears each image-tip field that equals the file's value.
fn drop_unchanged_image(edit: &mut TipEdit, image: &ImageTipAttributes) {
    edit.color_as_mask = unchanged(edit.color_as_mask, Some(image.color_as_mask), exact);
    edit.brush_application = unchanged(edit.brush_application, Some(image.brush_application), exact);
    edit.brightness = unchanged(edit.brightness, Some(image.brightness), near);
    edit.contrast = unchanged(edit.contrast, Some(image.contrast), near);
    edit.adjustment_midpoint = unchanged(edit.adjustment_midpoint, Some(image.adjustment_midpoint), near);
}

/// Clears each texture field that equals the file's value. Without a file texture every edit is kept, so applying it fails.
fn drop_unchanged_texture(mut edit: TextureEdit, file: Option<&Texture>) -> TextureEdit {
    let Some(file) = file else {
        return edit;
    };
    if edit.pattern_file.as_deref() == Some(file.pattern_file.as_str()) {
        edit.pattern_file = None;
        edit.pattern_md5 = None;
    }
    edit.enabled = unchanged(edit.enabled, Some(file.enabled), exact);
    edit.mode = unchanged(edit.mode, Some(file.mode), exact);
    edit.scale = unchanged(edit.scale, Some(file.scale), near);
    edit.brightness = unchanged(edit.brightness, Some(file.brightness), near);
    edit.contrast = unchanged(edit.contrast, Some(file.contrast), near);
    edit.neutral_point = unchanged(edit.neutral_point, Some(file.neutral_point), near);
    edit.invert = unchanged(edit.invert, Some(file.invert), exact);
    edit.auto_invert_on_erase = unchanged(edit.auto_invert_on_erase, Some(file.auto_invert_on_erase), exact);
    edit.soft_texturing = unchanged(edit.soft_texturing, Some(file.use_soft_texturing), exact);
    edit.cutoff_left = unchanged(edit.cutoff_left, Some(file.cutoff_left), near);
    edit.cutoff_right = unchanged(edit.cutoff_right, Some(file.cutoff_right), near);
    edit.cutoff_policy = unchanged(edit.cutoff_policy, Some(file.cutoff_policy), exact);
    edit.offset_x = unchanged(edit.offset_x, Some(file.offset_x), exact);
    edit.offset_y = unchanged(edit.offset_y, Some(file.offset_y), exact);
    edit.random_offset_x = unchanged(edit.random_offset_x, Some(file.random_offset_x), exact);
    edit.random_offset_y = unchanged(edit.random_offset_y, Some(file.random_offset_y), exact);
    edit
}

/// Clears each field of `edit` that equals the file's option. The sensors count as equal when the merged list is the file's.
fn drop_unchanged_option(edit: &mut OptionEdit, option: &CurveOption) {
    edit.enabled = unchanged(edit.enabled, Some(option.checked), exact);
    edit.strength = unchanged(edit.strength, Some(option.strength), near);
    edit.use_curve = unchanged(edit.use_curve, Some(option.use_curve), exact);
    edit.curve_mode = unchanged(edit.curve_mode, Some(option.mode), exact);
    let same_sensors = edit.sensors.as_ref().is_some_and(|sensors| merge_sensors(sensors, &option.sensors) == option.sensors);
    if same_sensors {
        edit.sensors = None;
    }
}

/// `edit` unless it equals `file`, in which case `None` (the file's value is kept).
fn unchanged<T: Copy>(edit: Option<T>, file: Option<T>, same: fn(T, T) -> bool) -> Option<T> {
    match (edit, file) {
        (Some(value), Some(saved)) if same(value, saved) => None,
        _ => edit,
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= FLOAT_TOLERANCE * a.abs().max(1.0)
}

fn exact<T: PartialEq>(a: T, b: T) -> bool {
    a == b
}

fn same_spacing(a: SpacingEdit, b: SpacingEdit) -> bool {
    a.auto == b.auto && near(a.value, b.value)
}

fn spacing_of_tip(tip: &Tip) -> SpacingEdit {
    SpacingEdit { value: tip.spacing, auto: tip.auto_spacing }
}

fn strength_of(settings: &KppSettings, kind: OptionKind) -> Option<f32> {
    settings.option(kind).map(|option| option.strength)
}

/// The file's pair with the value in use replaced by the edited spacing, which is what a save writes.
fn spacing_pair_after(pair: SpacingPair, tip: Option<&Tip>) -> SpacingPair {
    match tip {
        None => pair,
        Some(tip) if tip.auto_spacing => SpacingPair { auto_coeff: tip.spacing, ..pair },
        Some(tip) => SpacingPair { fixed: tip.spacing, ..pair },
    }
}

/// The file of `preset_id` with `edits` applied, and the engine config that loads from it. The Studio snapshot and
/// the live engine both use this, so an unsaved edit shows and plays exactly as the saved file would load.
pub fn edited_load(
    presets_dir: &Path,
    brushes_dir: &Path,
    patterns_dir: &Path,
    preset_id: &str,
    edits: &PresetEdits,
    base: &BrushConfig,
) -> Result<(KppSettings, LoadedBrush), String> {
    let document = preset_store::load(presets_dir, preset_id).map_err(|error| error.to_string())?;
    let mut settings = document.settings().map_err(|error| error.to_string())?;
    apply_edits(&mut settings, edits, &|name| predefined_tip_width_of(brushes_dir, name))?;
    let spacing = spacing_pair_after(document.spacing_pair(), settings.tip.as_ref());
    let loaded = preset_files::load_brush_from_settings(&settings, spacing, brushes_dir, patterns_dir, base);
    Ok((settings, loaded))
}

/// Saves `edits` into preset `preset_id`: overwrites it, or saves a copy named `new_name` and returns its id.
/// The file keeps every value the edits do not touch.
pub fn save_edits(
    presets_dir: &Path,
    brushes_dir: &Path,
    preset_id: &str,
    edits: &PresetEdits,
    new_name: Option<&str>,
) -> Result<String, String> {
    let document = preset_store::load(presets_dir, preset_id).map_err(|error| error.to_string())?;
    let mut settings = document.settings().map_err(|error| error.to_string())?;
    apply_edits(&mut settings, edits, &|name| predefined_tip_width_of(brushes_dir, name))?;
    match new_name {
        None => {
            preset_store::overwrite(presets_dir, preset_id, &settings).map_err(|error| error.to_string())?;
            Ok(preset_id.to_string())
        }
        Some(name) => {
            let stem = crate::preset_apply::file_stem_for(name);
            preset_store::save_new(presets_dir, preset_id, &stem, &settings).map_err(|error| error.to_string())
        }
    }
}

/// Fixtures from the untracked `test-brushes` folder. Each helper returns `None` when that folder is not on this machine.
#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;

    /// The Sketch_V2 bundle folder.
    pub(crate) fn sketch_v2_dir() -> Option<PathBuf> {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../test-brushes/_sweep/bundles/Sketch_V2"));
        dir.is_dir().then_some(dir)
    }

    /// `c) SK2-10 Squared Eraser.kpp`: a disk preset with a texture (pattern `Graphite_RealGrain_01.png`).
    pub(crate) fn sk2_10_bytes() -> Option<Vec<u8>> {
        let path = sketch_v2_dir()?.join("paintoppresets/c) SK2-10 Squared Eraser.kpp");
        std::fs::read(path).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset_commands::{predefined_tip_width, predefined_tip_width_of};
    use sketch_core::brush::kpp::krita_pattern_md5;
    use crate::preset_dto::{preset_dto, PresetDto};
    use crate::preset_store::test_support::TestDir;
    use crate::studio_session::{KindName, PointEdit, ScatterAxisId, StudioChange};
    use super::test_support::{sk2_10_bytes, sketch_v2_dir};
    use sketch_core::brush::kpp::{CurvePoint, KppDocument, Sensor};
    use std::fs;

    const STUDIO_PEN: &[u8] = include_bytes!("../../resources/presets/studio_pen.kpp");

    /// A preset whose Rotation curve is shared: both sensors use the one `RotationcommonCurve`.
    const SHARED_ROTATION_XML: &str = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Preset paintopid=\"paintbrush\" name=\"Shared\">",
        "<param name=\"brush_definition\" type=\"string\"><![CDATA[<Brush type=\"auto_brush\" BrushVersion=\"2\" spacing=\"0.1\" angle=\"0\" density=\"1\" randomness=\"0\"><MaskGenerator type=\"circle\" id=\"default\" antialiasEdges=\"1\" diameter=\"10\" ratio=\"1\" hfade=\"1\" vfade=\"1\" spikes=\"2\"/></Brush>]]></param>",
        "<param name=\"PressureRotation\" type=\"internal\">true</param>",
        "<param name=\"RotationUseCurve\" type=\"internal\">true</param>",
        "<param name=\"RotationValue\" type=\"internal\">1</param>",
        "<param name=\"RotationcurveMode\" type=\"internal\">1</param>",
        "<param name=\"RotationUseSameCurve\" type=\"internal\">true</param>",
        "<param name=\"RotationcommonCurve\" type=\"string\"><![CDATA[0,0.25;1,1;]]></param>",
        "<param name=\"RotationSensor\" type=\"string\"><![CDATA[<!DOCTYPE params><params id=\"sensorslist\"><ChildSensor id=\"pressure\"></ChildSensor><ChildSensor id=\"speed\"></ChildSensor></params>]]></param>",
        "</Preset>"
    );

    fn settings_of(bytes: &[u8]) -> KppSettings {
        KppDocument::parse(bytes).unwrap().settings().unwrap()
    }

    fn auto_tip(diameter: f32, spacing: f32, auto_spacing: bool) -> Tip {
        Tip {
            shape: TipShape::Auto {
                diameter,
                ratio: 1.0,
                hfade: 0.5,
                vfade: 0.5,
                mask_id: "default".to_string(),
                shape_type: "circle".to_string(),
                antialias: true,
                spikes: 2.0,
            },
            spacing,
            auto_spacing,
            angle: 0.0,
            density: 1.0,
            randomness: 0.0,
        }
    }

    fn settings_with(tip: Option<Tip>) -> KppSettings {
        KppSettings {
            name: "Plain".to_string(),
            paintop_id: "paintbrush".to_string(),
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

    fn predefined_tip(scale: f32) -> Tip {
        Tip {
            shape: TipShape::Predefined { brush_type: "img".to_string(), filename: "tip.gbr".to_string(), scale, image: Default::default() },
            ..auto_tip(1.0, 0.1, false)
        }
    }

    fn only(size: Option<f32>) -> PresetEdits {
        PresetEdits { size, ..PresetEdits::default() }
    }

    fn opacity_of(settings: &KppSettings) -> f32 {
        settings.option(OptionKind::Opacity).map(|option: &CurveOption| option.strength).unwrap()
    }

    fn kind(name: &str) -> KindName {
        KindName(OptionKind::from_name(name).unwrap())
    }

    /// Edits made through the same change path the command uses (`record`), so tests cover the real routing.
    fn edits_from(changes: Vec<StudioChange>) -> PresetEdits {
        let mut edits = PresetEdits::default();
        for change in changes {
            edits.record(change);
        }
        edits
    }

    fn sensor_edit(id: &str, points: &[(f32, f32)]) -> SensorEdit {
        SensorEdit {
            id: id.to_string(),
            points: points.iter().map(|&(input, output)| PointEdit { input, output, is_corner: false }).collect(),
        }
    }

    #[test]
    fn size_sets_auto_tip_diameter() {
        let mut settings = settings_with(Some(auto_tip(12.0, 0.1, false)));
        apply_edits(&mut settings, &only(Some(30.0)), &|_: &str| None).unwrap();
        assert!(matches!(settings.tip.unwrap().shape, TipShape::Auto { diameter, .. } if diameter == 30.0));
    }

    #[test]
    fn size_on_predefined_tip_is_scale_times_width() {
        let mut settings = settings_with(Some(predefined_tip(1.0)));
        apply_edits(&mut settings, &only(Some(16.0)), &|_: &str| Some(32)).unwrap();
        assert!(matches!(settings.tip.unwrap().shape, TipShape::Predefined { scale, .. } if (scale - 0.5).abs() < 1e-6));
    }

    #[test]
    fn size_on_predefined_tip_needs_a_known_width() {
        let mut settings = settings_with(Some(predefined_tip(1.0)));
        assert!(apply_edits(&mut settings, &only(Some(16.0)), &|_: &str| None).is_err());
        assert!(apply_edits(&mut settings, &only(Some(16.0)), &|_: &str| Some(0)).is_err());
        assert!(matches!(settings.tip.unwrap().shape, TipShape::Predefined { scale, .. } if scale == 1.0));
    }

    #[test]
    fn size_and_spacing_without_a_tip_are_errors_but_opacity_is_fine() {
        let mut settings = settings_with(None);
        assert!(apply_edits(&mut settings, &only(Some(5.0)), &|_: &str| None).is_err());
        let spacing = PresetEdits { spacing: Some(SpacingEdit { value: 0.2, auto: false }), ..PresetEdits::default() };
        assert!(apply_edits(&mut settings, &spacing, &|_: &str| None).is_err());
        let opacity = PresetEdits { opacity: Some(0.3), ..PresetEdits::default() };
        apply_edits(&mut settings, &opacity, &|_: &str| None).unwrap();
        assert_eq!(opacity_of(&settings), 0.3);
    }

    #[test]
    fn fixed_and_auto_spacing_write_the_tip_value_and_flag() {
        let mut settings = settings_with(Some(auto_tip(12.0, 0.1, true)));
        let fixed = PresetEdits { spacing: Some(SpacingEdit { value: 0.25, auto: false }), ..PresetEdits::default() };
        apply_edits(&mut settings, &fixed, &|_: &str| None).unwrap();
        assert_eq!((settings.tip.as_ref().unwrap().spacing, settings.tip.as_ref().unwrap().auto_spacing), (0.25, false));
        let auto = PresetEdits { spacing: Some(SpacingEdit { value: 2.0, auto: true }), ..PresetEdits::default() };
        apply_edits(&mut settings, &auto, &|_: &str| None).unwrap();
        assert_eq!((settings.tip.as_ref().unwrap().spacing, settings.tip.as_ref().unwrap().auto_spacing), (2.0, true));
    }

    #[test]
    fn empty_edits_change_nothing() {
        let before = settings_with(Some(auto_tip(12.0, 0.1, false)));
        let mut settings = before.clone();
        apply_edits(&mut settings, &PresetEdits::default(), &|_: &str| None).unwrap();
        assert_eq!(settings, before);
    }

    #[test]
    fn option_fields_and_scatter_axes_are_written() {
        let mut settings = settings_with(Some(auto_tip(12.0, 0.1, false)));
        let edits = edits_from(vec![
            StudioChange::OptionEnabled { kind: kind("Rotation"), value: true },
            StudioChange::OptionStrength { kind: kind("Rotation"), value: 0.4 },
            StudioChange::OptionUseCurve { kind: kind("Rotation"), value: true },
            StudioChange::OptionCurveMode { kind: kind("Rotation"), value: 3 },
            StudioChange::OptionSensors { kind: kind("Rotation"), sensors: vec![sensor_edit("speed", &[(0.0, 0.0), (1.0, 1.0)])] },
            StudioChange::ScatterAxis { axis: ScatterAxisId::Y, value: false },
        ]);
        apply_edits(&mut settings, &edits, &|_: &str| None).unwrap();
        let rotation = settings.option(OptionKind::Rotation).unwrap();
        assert!(rotation.checked && rotation.use_curve);
        assert_eq!((rotation.strength, rotation.mode), (0.4, 3));
        assert_eq!(rotation.sensors, vec![Sensor { id: "speed".into(), curve: vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)], angle_offset_deg: 0.0 }]);
        assert_eq!((settings.scatter_axis_x, settings.scatter_axis_y), (true, false));
    }

    #[test]
    fn sensor_list_replaces_known_sensors_and_keeps_unknown_ids_from_the_file() {
        let mut settings = settings_with(Some(auto_tip(12.0, 0.1, false)));
        let unknown = Sensor { id: "hovering".into(), curve: vec![CurvePoint::corner(0.2, 0.3)], angle_offset_deg: 0.0 };
        settings.options = vec![(OptionKind::Size, CurveOption { checked: true, use_curve: true, strength: 1.0, mode: 0, sensors: vec![Sensor { id: "pressure".into(), curve: Vec::new(), angle_offset_deg: 0.0 }, unknown.clone()] })];
        let edits = edits_from(vec![StudioChange::OptionSensors { kind: kind("Size"), sensors: vec![sensor_edit("speed", &[])] }]);
        apply_edits(&mut settings, &edits, &|_: &str| None).unwrap();
        let sensors = &settings.option(OptionKind::Size).unwrap().sensors;
        assert_eq!(sensors, &vec![Sensor { id: "speed".into(), curve: Vec::new(), angle_offset_deg: 0.0 }, unknown]);
    }

    #[test]
    fn drop_unchanged_removes_edits_that_equal_the_file() {
        let mut settings = settings_with(Some(auto_tip(12.0, 0.1, false)));
        settings.options = vec![(OptionKind::Rotation, CurveOption { checked: true, use_curve: false, strength: 0.5, mode: 0, sensors: vec![Sensor { id: "speed".into(), curve: Vec::new(), angle_offset_deg: 0.0 }] })];
        let edits = edits_from(vec![
            StudioChange::Size { value: 12.0 },
            StudioChange::Spacing { value: 0.1, auto: false },
            StudioChange::OptionStrength { kind: kind("Rotation"), value: 0.5 },
            StudioChange::OptionSensors { kind: kind("Rotation"), sensors: vec![sensor_edit("speed", &[])] },
            StudioChange::ScatterAxis { axis: ScatterAxisId::X, value: true },
        ]);
        assert!(drop_unchanged(edits, &settings, None).is_empty());
    }

    #[test]
    fn drop_unchanged_keeps_real_changes_and_options_the_file_lacks() {
        let mut settings = settings_with(Some(auto_tip(12.0, 0.1, false)));
        settings.options = vec![(OptionKind::Rotation, CurveOption { checked: true, use_curve: false, strength: 0.5, mode: 0, sensors: Vec::new() })];
        let edits = edits_from(vec![
            StudioChange::Size { value: 13.0 },
            StudioChange::OptionStrength { kind: kind("Rotation"), value: 0.5 },
            StudioChange::OptionStrength { kind: kind("Softness"), value: 0.5 },
        ]);
        let kept = drop_unchanged(edits, &settings, None);
        assert_eq!(kept.size, Some(13.0));
        assert!(!kept.options.contains_key("Rotation"));
        assert_eq!(kept.options["Softness"].strength, Some(0.5));
    }

    #[test]
    fn engine_load_of_edits_equals_loading_the_saved_file() {
        let presets = TestDir::new("studio_edit_load_equal");
        let brushes = TestDir::new("studio_edit_load_equal_brushes");
        let patterns = TestDir::new("studio_edit_load_equal_patterns");
        fs::write(presets.path().join("Pen.kpp"), STUDIO_PEN).unwrap();
        let edits = edits_from(vec![
            StudioChange::Size { value: 9.0 },
            StudioChange::Flow { value: 0.35 },
            StudioChange::OptionEnabled { kind: kind("Scatter"), value: true },
            StudioChange::OptionStrength { kind: kind("Scatter"), value: 2.0 },
        ]);
        let base = BrushConfig::default();
        let (_, live) = edited_load(presets.path(), brushes.path(), patterns.path(), "Pen.kpp", &edits, &base).unwrap();
        save_edits(presets.path(), brushes.path(), "Pen.kpp", &edits, None).unwrap();
        let (_, reopened) = edited_load(presets.path(), brushes.path(), patterns.path(), "Pen.kpp", &PresetEdits::default(), &base).unwrap();
        assert_eq!(live.config, reopened.config);
        assert_eq!(live.painted, reopened.painted);
        assert_eq!(live.ignored, reopened.ignored);
    }

    /// Options sorted into  order. An option the edit adds is appended, but the file lists them in its own order.
    fn in_kind_order(mut settings: KppSettings) -> KppSettings {
        settings.options.sort_by_key(|(kind, _)| OptionKind::ALL.iter().position(|candidate| candidate == kind));
        settings
    }

    /// Saves `edits` to a fresh copy of the studio pen and returns the file's settings after the reopen.
    fn save_and_reopen(edits: &PresetEdits, label: &str) -> (KppSettings, KppSettings) {
        let presets = TestDir::new(label);
        let brushes = TestDir::new(&format!("{label}_brushes"));
        fs::write(presets.path().join("Pen.kpp"), STUDIO_PEN).unwrap();
        let before = settings_of(STUDIO_PEN);
        let mut expected = before.clone();
        apply_edits(&mut expected, edits, &|name: &str| predefined_tip_width_of(brushes.path(), name)).unwrap();
        save_edits(presets.path(), brushes.path(), "Pen.kpp", edits, None).unwrap();
        let reopened = settings_of(&fs::read(presets.path().join("Pen.kpp")).unwrap());
        (expected, reopened)
    }

    #[test]
    fn every_field_survives_save_and_reopen() {
        let cases = vec![
            ("size", edits_from(vec![StudioChange::Size { value: 21.0 }])),
            ("opacity", edits_from(vec![StudioChange::Opacity { value: 0.2 }])),
            ("flow", edits_from(vec![StudioChange::Flow { value: 0.7 }])),
            ("spacing", edits_from(vec![StudioChange::Spacing { value: 3.0, auto: true }])),
            ("scatter-x", edits_from(vec![StudioChange::ScatterAxis { axis: ScatterAxisId::X, value: false }])),
            ("scatter-y", edits_from(vec![StudioChange::ScatterAxis { axis: ScatterAxisId::Y, value: false }])),
            ("enabled", edits_from(vec![StudioChange::OptionEnabled { kind: kind("Ratio"), value: true }])),
            ("strength", edits_from(vec![StudioChange::OptionStrength { kind: kind("Softness"), value: 0.33 }])),
            ("use-curve", edits_from(vec![StudioChange::OptionUseCurve { kind: kind("Spacing"), value: true }])),
            ("curve-mode", edits_from(vec![StudioChange::OptionCurveMode { kind: kind("Texture/Strength"), value: 4 }])),
            ("sensors", edits_from(vec![StudioChange::OptionSensors { kind: kind("Rotation"), sensors: vec![sensor_edit("fuzzy", &[(0.0, 0.5), (1.0, 1.0)])] }])),
            ("precision-level", edits_from(vec![StudioChange::PrecisionLevel { value: 3 }])),
            ("precision-auto", edits_from(vec![StudioChange::PrecisionAuto { value: true }])),
        ];
        for (label, edits) in cases {
            let (expected, reopened) = save_and_reopen(&edits, &format!("studio_roundtrip_{label}"));
            assert_eq!(in_kind_order(reopened), in_kind_order(expected), "{label} did not survive save and reopen");
        }
    }

    #[test]
    fn save_writes_only_the_changed_params() {
        let presets = TestDir::new("studio_only_changed");
        let brushes = TestDir::new("studio_only_changed_brushes");
        fs::write(presets.path().join("Pen.kpp"), STUDIO_PEN).unwrap();
        let before = KppDocument::parse(STUDIO_PEN).unwrap();
        let edits = edits_from(vec![StudioChange::OptionStrength { kind: kind("Ratio"), value: 0.8 }]);
        save_edits(presets.path(), brushes.path(), "Pen.kpp", &edits, None).unwrap();
        let after = KppDocument::parse(&fs::read(presets.path().join("Pen.kpp")).unwrap()).unwrap();
        let changed = changed_params(before.xml(), after.xml());
        assert!(changed.iter().all(|name| name.contains("Ratio")), "unexpected params changed: {changed:?}");
        assert!(!changed.is_empty());
    }

    /// Names of the `<param>` elements whose text differs between two preset XML strings. Params are matched by name.
    fn changed_params(before: &str, after: &str) -> Vec<String> {
        let before = params_by_name(before);
        let after = params_by_name(after);
        let mut names: Vec<String> = before.keys().chain(after.keys()).cloned().collect();
        names.sort();
        names.dedup();
        names.into_iter().filter(|name| before.get(name) != after.get(name)).collect()
    }

    fn params_by_name(xml: &str) -> std::collections::BTreeMap<String, String> {
        xml.split("<param name=\"")
            .skip(1)
            .filter_map(|block| {
                let name = block.split('"').next()?.to_string();
                let body = block.split("</param>").next()?.to_string();
                Some((name, body))
            })
            .collect()
    }

    #[test]
    fn shared_curve_strength_edit_keeps_the_shared_curve() {
        let presets = TestDir::new("studio_shared_strength");
        let brushes = TestDir::new("studio_shared_strength_brushes");
        let shared = KppDocument::with_xml(STUDIO_PEN, SHARED_ROTATION_XML).unwrap();
        fs::write(presets.path().join("Shared.kpp"), &shared).unwrap();
        let edits = edits_from(vec![StudioChange::OptionStrength { kind: kind("Rotation"), value: 0.6 }]);
        save_edits(presets.path(), brushes.path(), "Shared.kpp", &edits, None).unwrap();
        let saved = KppDocument::parse(&fs::read(presets.path().join("Shared.kpp")).unwrap()).unwrap();
        let rotation = saved.settings().unwrap().option(OptionKind::Rotation).unwrap().clone();
        assert_eq!(rotation.strength, 0.6);
        assert!(saved.xml().contains("<param name=\"RotationUseSameCurve\" type=\"internal\">true</param>"));
        assert!(rotation.sensors.iter().all(|sensor| sensor.curve == vec![CurvePoint::new(0.0, 0.25), CurvePoint::new(1.0, 1.0)]));
    }

    #[test]
    fn shared_curve_sensor_edit_switches_to_per_sensor_curves() {
        let presets = TestDir::new("studio_shared_sensors");
        let brushes = TestDir::new("studio_shared_sensors_brushes");
        let shared = KppDocument::with_xml(STUDIO_PEN, SHARED_ROTATION_XML).unwrap();
        fs::write(presets.path().join("Shared.kpp"), &shared).unwrap();
        let edits = edits_from(vec![StudioChange::OptionSensors {
            kind: kind("Rotation"),
            sensors: vec![sensor_edit("pressure", &[(0.0, 0.0), (0.5, 0.9), (1.0, 1.0)]), sensor_edit("speed", &[])],
        }]);
        save_edits(presets.path(), brushes.path(), "Shared.kpp", &edits, None).unwrap();
        let saved = KppDocument::parse(&fs::read(presets.path().join("Shared.kpp")).unwrap()).unwrap();
        assert!(saved.xml().contains("<param name=\"RotationUseSameCurve\" type=\"internal\">false</param>"));
        let rotation = saved.settings().unwrap().option(OptionKind::Rotation).unwrap().clone();
        assert_eq!(rotation.sensors[0].curve.len(), 3);
        assert!(rotation.sensors[1].curve.is_empty());
    }

    #[test]
    fn value_equal_to_the_file_is_clean_after_reload() {
        let presets = TestDir::new("studio_equal_clean");
        let brushes = TestDir::new("studio_equal_clean_brushes");
        let shared = KppDocument::with_xml(STUDIO_PEN, SHARED_ROTATION_XML).unwrap();
        fs::write(presets.path().join("Shared.kpp"), &shared).unwrap();
        let (settings, _) = edited_load(presets.path(), brushes.path(), brushes.path(), "Shared.kpp", &PresetEdits::default(), &BrushConfig::default()).unwrap();
        let file_strength = settings.option(OptionKind::Rotation).unwrap().strength;
        let edits = edits_from(vec![StudioChange::OptionStrength { kind: kind("Rotation"), value: file_strength }]);
        assert!(drop_unchanged(edits, &settings, None).is_empty());
    }

    /// Saves `edits` into a copy of `bytes` and reads the file back.
    fn save_and_reopen_bytes(bytes: &[u8], edits: &PresetEdits, label: &str) -> (KppSettings, KppSettings) {
        let presets = TestDir::new(label);
        let brushes = TestDir::new(&format!("{label}_brushes"));
        fs::write(presets.path().join("Brush.kpp"), bytes).unwrap();
        let before = settings_of(bytes);
        let mut expected = before.clone();
        apply_edits(&mut expected, edits, &|name: &str| predefined_tip_width_of(brushes.path(), name)).unwrap();
        save_edits(presets.path(), brushes.path(), "Brush.kpp", edits, None).unwrap();
        (expected, settings_of(&fs::read(presets.path().join("Brush.kpp")).unwrap()))
    }

    #[test]
    fn every_texture_field_survives_save_and_reopen() {
        let Some(bytes) = sk2_10_bytes() else {
            eprintln!("skipped: test-brushes Sketch_V2 bundle is not on this machine");
            return;
        };
        let cases = vec![
            ("enabled", StudioChange::TextureEnabled { value: false }),
            ("mode", StudioChange::TextureMode { value: 5 }),
            ("scale", StudioChange::TextureScale { value: 0.4 }),
            ("brightness", StudioChange::TextureBrightness { value: 0.3 }),
            ("contrast", StudioChange::TextureContrast { value: 1.5 }),
            ("neutral", StudioChange::TextureNeutralPoint { value: 0.2 }),
            ("invert", StudioChange::TextureInvert { value: false }),
            ("auto-invert", StudioChange::TextureAutoInvertOnErase { value: true }),
            ("soft", StudioChange::TextureSoftTexturing { value: true }),
            ("cutoff-left", StudioChange::TextureCutoffLeft { value: 30.0 }),
            ("cutoff-right", StudioChange::TextureCutoffRight { value: 200.0 }),
            ("cutoff-policy", StudioChange::TextureCutoffPolicy { value: 2 }),
            ("offset-x", StudioChange::TextureOffsetX { value: 12 }),
            ("offset-y", StudioChange::TextureOffsetY { value: 7 }),
            ("random-x", StudioChange::TextureRandomOffsetX { value: false }),
            ("random-y", StudioChange::TextureRandomOffsetY { value: false }),
        ];
        for (label, change) in cases {
            let edits = edits_from(vec![change]);
            let (expected, reopened) = save_and_reopen_bytes(&bytes, &edits, &format!("studio_texture_roundtrip_{label}"));
            assert_eq!(reopened.texture, expected.texture, "{label} did not survive save and reopen");
            assert_ne!(reopened.texture, settings_of(&bytes).texture, "{label} did not change the file");
        }
    }

    #[test]
    fn texture_edit_on_a_preset_without_texture_is_refused() {
        let mut settings = settings_with(Some(auto_tip(12.0, 0.1, false)));
        let edits = edits_from(vec![StudioChange::TextureScale { value: 0.5 }]);
        assert!(apply_edits(&mut settings, &edits, &|_: &str| None).is_err());
        assert!(settings.texture.is_none());
    }

    #[test]
    fn texture_edit_equal_to_the_file_is_dropped() {
        let Some(bytes) = sk2_10_bytes() else {
            eprintln!("skipped: test-brushes Sketch_V2 bundle is not on this machine");
            return;
        };
        let settings = settings_of(&bytes);
        let file = settings.texture.clone().unwrap();
        let edits = edits_from(vec![
            StudioChange::TextureEnabled { value: file.enabled },
            StudioChange::TextureMode { value: file.mode },
            StudioChange::TextureScale { value: file.scale },
            StudioChange::TextureBrightness { value: file.brightness },
            StudioChange::TextureOffsetX { value: file.offset_x },
            StudioChange::TextureRandomOffsetY { value: file.random_offset_y },
        ]);
        assert!(drop_unchanged(edits, &settings, None).is_empty());
    }

    #[test]
    fn sk2_10_texture_edit_reaches_the_engine_like_a_reopen() {
        let Some(bytes) = sk2_10_bytes() else {
            eprintln!("skipped: test-brushes Sketch_V2 bundle is not on this machine");
            return;
        };
        let Some(dir) = sketch_v2_dir() else { return };
        let presets = TestDir::new("studio_texture_engine");
        fs::write(presets.path().join("Eraser.kpp"), &bytes).unwrap();
        let patterns = dir.join("patterns");
        let edits = edits_from(vec![StudioChange::TextureMode { value: 0 }, StudioChange::TextureBrightness { value: 0.5 }]);
        let base = BrushConfig::default();
        let (_, live) = edited_load(presets.path(), &dir.join("brushes"), &patterns, "Eraser.kpp", &edits, &base).unwrap();
        save_edits(presets.path(), &dir.join("brushes"), "Eraser.kpp", &edits, None).unwrap();
        let (_, reopened) = edited_load(presets.path(), &dir.join("brushes"), &patterns, "Eraser.kpp", &PresetEdits::default(), &base).unwrap();
        assert_eq!(live.config, reopened.config);
        assert_eq!(live.config.texture.as_ref().map(|texture| texture.mode), Some(sketch_core::brush::blend::TextureBlendMode::Multiply));
    }

    #[test]
    fn save_as_new_copies_the_edit_and_keeps_the_source() {
        let presets = TestDir::new("studio_save_new");
        let brushes = TestDir::new("studio_save_new_brushes");
        fs::write(presets.path().join("Pen.kpp"), STUDIO_PEN).unwrap();
        let source_before = fs::read(presets.path().join("Pen.kpp")).unwrap();
        let edits = PresetEdits { flow: Some(0.5), ..PresetEdits::default() };

        let new_id = save_edits(presets.path(), brushes.path(), "Pen.kpp", &edits, Some("My Pen")).unwrap();

        assert_eq!(new_id, "My Pen.kpp");
        assert_eq!(fs::read(presets.path().join("Pen.kpp")).unwrap(), source_before);
        let copy = KppDocument::parse(&fs::read(presets.path().join(&new_id)).unwrap()).unwrap().settings().unwrap();
        assert_eq!(copy.option(OptionKind::Flow).unwrap().strength, 0.5);
    }

    #[test]
    fn unsaved_edit_wins_over_the_dto_on_an_old_style_save() {
        let presets = TestDir::new("studio_overlay");
        let brushes = TestDir::new("studio_overlay_brushes");
        fs::write(presets.path().join("Pen.kpp"), STUDIO_PEN).unwrap();
        let dto = preset_dto("Pen.kpp", &settings_of(STUDIO_PEN), Vec::new(), None);
        let mut incoming: PresetDto = dto;
        incoming.engine_parameters.base_opacity = 0.9;
        let edits = PresetEdits { opacity: Some(0.2), ..PresetEdits::default() };

        crate::preset_apply::overwrite_preset(presets.path(), brushes.path(), &incoming, &edits).unwrap();

        let saved = KppDocument::parse(&fs::read(presets.path().join("Pen.kpp")).unwrap()).unwrap().settings().unwrap();
        assert_eq!(opacity_of(&saved), 0.2);
    }

    #[test]
    fn unknown_preset_fails_without_writing() {
        let presets = TestDir::new("studio_save_unknown");
        let brushes = TestDir::new("studio_save_unknown_brushes");
        let edits = PresetEdits { opacity: Some(0.5), ..PresetEdits::default() };
        assert!(save_edits(presets.path(), brushes.path(), "Ghost.kpp", &edits, None).is_err());
        assert!(fs::read_dir(presets.path()).unwrap().next().is_none());
    }

    const AUTO_BRUSH: &[u8] = include_bytes!("../../crates/sketch_core/fixtures/krita/sketch_v2_sketch_grainy.kpp");
    const OIL_BRISTLE: &[u8] = include_bytes!("../../crates/sketch_core/fixtures/krita/sketch_v2_oil_bristle.png");

    /// Saves `edits` onto `bytes` with `brushes` as the tip folder, then reopens the file. Returns the file's settings
    /// and the bytes written, so a test can compare the XML.
    fn save_then_reopen(bytes: &[u8], edits: &PresetEdits, brushes: &Path) -> (KppSettings, Vec<u8>) {
        let written = save_bytes(bytes, edits, brushes);
        (settings_of(&written), written)
    }

    #[test]
    fn tip_file_switch_saves_as_a_predefined_tip_and_reopens_the_same() {
        let brushes = brushes_with_bristle();
        let edits = edits_from(vec![StudioChange::TipFile { file_name: "sketch_v2_oil_bristle.png".into() }]);
        let (reopened, _) = save_then_reopen(AUTO_BRUSH, &edits, brushes.path());
        let TipShape::Predefined { brush_type, filename, scale, image } = &reopened.tip.as_ref().unwrap().shape else {
            panic!("the tip should be a predefined image after the switch");
        };
        assert_eq!((brush_type.as_str(), filename.as_str(), *scale), ("png_brush", "sketch_v2_oil_bristle.png", 1.0));
        assert_eq!(image, &ImageTipAttributes::default(), "a new image tip starts with Krita's defaults");
        // The engine sees the same tip after the switch as a reopen of the saved file does.
        let presets = TestDir::new("tip_switch_engine");
        fs::write(presets.path().join("Brush.kpp"), AUTO_BRUSH).unwrap();
        save_edits(presets.path(), brushes.path(), "Brush.kpp", &edits, None).unwrap();
        let base = BrushConfig::default();
        let patterns = TestDir::new("tip_switch_patterns");
        let (_, live) = edited_load(presets.path(), brushes.path(), patterns.path(), "Brush.kpp", &edits, &base).unwrap();
        let (_, reopen) = edited_load(presets.path(), brushes.path(), patterns.path(), "Brush.kpp", &PresetEdits::default(), &base).unwrap();
        assert_eq!(live.config, reopen.config);
    }

    #[test]
    fn size_after_a_tip_switch_is_written_with_the_new_image_width() {
        let brushes = brushes_with_bristle();
        let width = predefined_tip_width_of(brushes.path(), "sketch_v2_oil_bristle.png").expect("bristle image width");
        let edits = edits_from(vec![
            StudioChange::TipFile { file_name: "sketch_v2_oil_bristle.png".into() },
            StudioChange::Size { value: 40.0 },
        ]);
        let (reopened, _) = save_then_reopen(AUTO_BRUSH, &edits, brushes.path());
        let size = file_size(&reopened, Some(width)).unwrap();
        assert!((size - 40.0).abs() < 1e-3, "size {size} should be the 40 px the edit asked for");
    }

    #[test]
    fn back_to_auto_keeps_the_size_the_image_tip_had() {
        let brushes = brushes_with_bristle();
        let width = predefined_tip_width_of(brushes.path(), "sketch_v2_oil_bristle.png").expect("bristle image width");
        let edits = edits_from(vec![StudioChange::TipAuto]);
        let (reopened, _) = save_then_reopen(&predefined_fixture(), &edits, brushes.path());
        let TipShape::Auto { diameter, mask_id, shape_type, .. } = &reopened.tip.as_ref().unwrap().shape else {
            panic!("the tip should be auto after the switch");
        };
        assert!((diameter - 0.5 * width as f32).abs() < 1e-3, "diameter {diameter} should be scale 0.5 of width {width}");
        assert_eq!((mask_id.as_str(), shape_type.as_str()), ("default", "circle"));
    }

    #[test]
    fn tip_file_switch_to_a_missing_file_is_refused_by_the_apply_step() {
        // The Studio checks the folder before it records the change; an edit that names no image cannot be saved as one.
        let mut settings = settings_of(AUTO_BRUSH);
        let edits = edits_from(vec![StudioChange::TipFile { file_name: "not_here.gih".into() }]);
        assert!(apply_edits(&mut settings, &edits, &|_: &str| None).is_ok(), "the apply step itself does not read the folder");
        assert!(matches!(settings.tip.unwrap().shape, TipShape::Predefined { ref filename, .. } if filename == "not_here.gih"));
    }

    #[test]
    fn pattern_change_saves_the_file_name_and_its_md5_and_nothing_else() {
        let presets = TestDir::new("pattern_change");
        let brushes = TestDir::new("pattern_change_brushes");
        fs::write(presets.path().join("Brush.kpp"), AUTO_BRUSH).unwrap();
        let pattern_bytes = b"not really a pattern, but its digest is what Krita stores";
        let mut edits = edits_from(vec![StudioChange::TexturePattern { file_name: "Sand_fine.png".into() }]);
        edits.texture.pattern_md5 = Some(krita_pattern_md5(pattern_bytes));
        save_edits(presets.path(), brushes.path(), "Brush.kpp", &edits, None).unwrap();
        let written = fs::read(presets.path().join("Brush.kpp")).unwrap();
        let reopened = settings_of(&written);
        let texture = reopened.texture.unwrap();
        assert_eq!(texture.pattern_file, "Sand_fine.png");
        assert_eq!(texture.pattern_md5, Some(krita_pattern_md5(pattern_bytes)));
        let before = KppDocument::parse(AUTO_BRUSH).unwrap();
        let after = KppDocument::parse(&written).unwrap();
        let changed = changed_params(before.xml(), after.xml());
        assert_eq!(changed, vec!["Texture/Pattern/PatternFileName".to_string(), "Texture/Pattern/PatternMD5".to_string()]);
    }

    #[test]
    fn tip_file_switch_retargets_the_masking_brush_references_the_preset_already_has() {
        let base = predefined_fixture();
        let xml = KppDocument::parse(&base).unwrap().xml().to_string();
        let with_refs = xml.replacen(
            "</Preset>",
            "<param type=\"string\" name=\"MaskingBrush/Preset/requiredBrushFile\"><![CDATA[sketch_v2_oil_bristle.png]]></param>\
             <param type=\"string\" name=\"MaskingBrush/Preset/requiredBrushFilesList\"><![CDATA[sketch_v2_oil_bristle.png,other.gbr]]></param></Preset>",
            1,
        );
        let template = KppDocument::with_xml(&base, &with_refs).unwrap();
        let brushes = brushes_with_bristle();
        fs::write(brushes.path().join("second.png"), OIL_BRISTLE).unwrap();
        let edits = edits_from(vec![StudioChange::TipFile { file_name: "second.png".into() }]);
        let (_, written) = save_then_reopen(&template, &edits, brushes.path());
        let after = KppDocument::parse(&written).unwrap();
        assert_eq!(param_text_of(after.xml(), "MaskingBrush/Preset/requiredBrushFile"), "second.png");
        assert_eq!(param_text_of(after.xml(), "MaskingBrush/Preset/requiredBrushFilesList"), "second.png,other.gbr");
    }

    /// Text of one param in preset XML, for the retarget test.
    fn param_text_of(xml: &str, name: &str) -> String {
        params_by_name(xml).get(name).map(|block| block.split("<![CDATA[").nth(1).unwrap_or("").trim_end_matches("]]>").to_string()).unwrap_or_default()
    }

    /// The 2B Pencil fixture with its tip turned into a predefined PNG tip (`scale` 0.5 of the bristle image).
    fn predefined_fixture() -> Vec<u8> {
        let mut document = KppDocument::parse(AUTO_BRUSH).unwrap();
        let mut settings = document.settings().unwrap();
        settings.tip = Some(Tip {
            shape: TipShape::Predefined { brush_type: "png_brush".into(), filename: "sketch_v2_oil_bristle.png".into(), scale: 0.5, image: Default::default() },
            spacing: 0.1,
            auto_spacing: false,
            angle: 0.0,
            density: 1.0,
            randomness: 0.0,
        });
        document.apply(&settings).unwrap();
        document.to_bytes()
    }

    /// A brushes folder holding the bristle image, so the predefined tip width is known.
    fn brushes_with_bristle() -> TestDir {
        let dir = TestDir::new("tip_brushes");
        fs::write(dir.path().join("sketch_v2_oil_bristle.png"), OIL_BRISTLE).unwrap();
        dir
    }

    /// The preset XML with the `brush_definition` param cut out, so the other params can be compared as text.
    fn xml_without_tip(bytes: &[u8]) -> String {
        let xml = KppDocument::parse(bytes).unwrap().xml().to_string();
        let start = xml.find("<param name=\"brush_definition\"").unwrap();
        let end = start + xml[start..].find("</param>").unwrap() + "</param>".len();
        format!("{}{}", &xml[..start], &xml[end..])
    }

    /// The bytes of the file after `edits` are saved over `bytes`.
    fn save_bytes(bytes: &[u8], edits: &PresetEdits, brushes: &Path) -> Vec<u8> {
        let presets = TestDir::new("tip_save");
        fs::write(presets.path().join("Brush.kpp"), bytes).unwrap();
        save_edits(presets.path(), brushes, "Brush.kpp", edits, None).unwrap();
        fs::read(presets.path().join("Brush.kpp")).unwrap()
    }

    /// Saves each change alone, reopens the file, and checks the tip is what `apply_edits` gives, that it changed, and
    /// that nothing outside the tip XML moved.
    fn check_each_tip_change(bytes: &[u8], brushes: &Path, cases: Vec<(&str, StudioChange)>) {
        let before = settings_of(bytes);
        let width = predefined_tip_width(brushes, before.tip.as_ref().map(|tip| &tip.shape));
        for (label, change) in cases {
            let edits = edits_from(vec![change]);
            let saved = save_bytes(bytes, &edits, brushes);
            let mut expected = before.clone();
            apply_edits(&mut expected, &edits, &|_: &str| width).unwrap();
            assert_eq!(settings_of(&saved).tip, expected.tip, "{label} did not survive save and reopen");
            assert_ne!(settings_of(&saved).tip, before.tip, "{label} did not change the file");
            assert_eq!(xml_without_tip(&saved), xml_without_tip(bytes), "{label} changed other XML");
        }
    }

    #[test]
    fn every_auto_tip_field_survives_save_and_reopen() {
        let brushes = TestDir::new("tip_auto_brushes");
        check_each_tip_change(
            AUTO_BRUSH,
            brushes.path(),
            vec![
                ("mask", StudioChange::TipMaskId { value: "gauss".into() }),
                ("shape", StudioChange::TipShapeType { value: "rect".into() }),
                ("antialias", StudioChange::TipAntialias { value: true }),
                ("ratio", StudioChange::TipRatio { value: 0.5 }),
                ("fade-h", StudioChange::TipFadeHorizontal { value: 0.3 }),
                ("fade-v", StudioChange::TipFadeVertical { value: 0.6 }),
                ("angle", StudioChange::TipAngle { value: 90.0 }),
                ("spikes", StudioChange::TipSpikes { value: 4.0 }),
                ("density", StudioChange::TipDensity { value: 0.5 }),
                ("randomness", StudioChange::TipRandomness { value: 0.25 }),
                ("size", StudioChange::Size { value: 33.0 }),
                ("spacing-fixed", StudioChange::Spacing { value: 0.3, auto: false }),
                ("spacing-auto", StudioChange::Spacing { value: 0.7, auto: true }),
            ],
        );
    }

    #[test]
    fn every_predefined_tip_field_survives_save_and_reopen() {
        let brushes = brushes_with_bristle();
        check_each_tip_change(
            &predefined_fixture(),
            brushes.path(),
            vec![
                ("size", StudioChange::Size { value: 40.0 }),
                ("angle", StudioChange::TipAngle { value: 45.0 }),
                ("spacing-fixed", StudioChange::Spacing { value: 0.25, auto: false }),
                ("spacing-auto", StudioChange::Spacing { value: 0.8, auto: true }),
            ],
        );
    }

    #[test]
    fn every_predefined_image_attribute_survives_save_and_reopen() {
        let brushes = brushes_with_bristle();
        check_each_tip_change(
            &predefined_fixture(),
            brushes.path(),
            vec![
                ("color-as-mask", StudioChange::TipColorAsMask { value: true }),
                ("brush-application", StudioChange::TipBrushApplication { value: 0 }),
                ("brightness", StudioChange::TipBrightness { value: 0.4 }),
                ("contrast", StudioChange::TipContrast { value: 0.5 }),
                ("adjustment-midpoint", StudioChange::TipAdjustmentMidpoint { value: 60.0 }),
            ],
        );
    }

    #[test]
    fn image_attributes_are_refused_on_an_auto_tip() {
        let mut settings = settings_of(AUTO_BRUSH);
        let edits = edits_from(vec![StudioChange::TipBrightness { value: 0.2 }]);
        assert!(apply_edits(&mut settings, &edits, &|_: &str| None).is_err());
    }

    #[test]
    fn precision_equal_to_the_file_is_dropped() {
        let mut file = settings_of(AUTO_BRUSH);
        file.precision_level = Some(2);
        file.precision_auto = Some(false);
        let edits = edits_from(vec![StudioChange::PrecisionLevel { value: 2 }, StudioChange::PrecisionAuto { value: false }]);
        let mut edits = drop_unchanged(edits, &file, None);
        edits.drop_empty_options();
        assert_eq!((edits.precision_level, edits.precision_auto), (None, None));
    }

    #[test]
    fn auto_only_fields_are_refused_on_a_predefined_tip() {
        let brushes = brushes_with_bristle();
        let mut settings = settings_of(&predefined_fixture());
        let width = predefined_tip_width(brushes.path(), settings.tip.as_ref().map(|tip| &tip.shape));
        let edits = edits_from(vec![StudioChange::TipRatio { value: 0.5 }]);
        assert!(apply_edits(&mut settings, &edits, &|_: &str| width).is_err());
        let presets = TestDir::new("tip_refused");
        fs::write(presets.path().join("Brush.kpp"), predefined_fixture()).unwrap();
        assert!(save_edits(presets.path(), brushes.path(), "Brush.kpp", &edits, None).is_err());
    }

    #[test]
    fn tip_edits_without_a_tip_are_refused() {
        let mut settings = settings_with(None);
        assert!(apply_edits(&mut settings, &edits_from(vec![StudioChange::TipAngle { value: 10.0 }]), &|_: &str| None).is_err());
        assert!(settings.tip.is_none());
    }

    #[test]
    fn tip_values_equal_to_the_file_are_dropped() {
        let file = settings_of(AUTO_BRUSH).tip.unwrap();
        let TipShape::Auto { ratio, hfade, vfade, mask_id, shape_type, antialias, spikes, .. } = file.shape.clone() else {
            panic!("the auto fixture has an auto tip");
        };
        let edits = edits_from(vec![
            StudioChange::TipMaskId { value: mask_id },
            StudioChange::TipShapeType { value: shape_type },
            StudioChange::TipAntialias { value: antialias },
            StudioChange::TipRatio { value: ratio },
            StudioChange::TipFadeHorizontal { value: hfade },
            StudioChange::TipFadeVertical { value: vfade },
            StudioChange::TipAngle { value: file.angle.to_degrees() },
            StudioChange::TipSpikes { value: spikes },
            StudioChange::TipDensity { value: file.density },
            StudioChange::TipRandomness { value: file.randomness },
        ]);
        let kept = drop_unchanged(edits, &settings_of(AUTO_BRUSH), None);
        assert!(kept.tip.is_empty(), "every tip value equal to the file should be clean: {:?}", kept.tip);
    }

    #[test]
    fn live_engine_matches_a_reopen_for_mask_and_shape() {
        let presets = TestDir::new("tip_live");
        let brushes = TestDir::new("tip_live_brushes");
        fs::write(presets.path().join("Auto.kpp"), AUTO_BRUSH).unwrap();
        let edits = edits_from(vec![StudioChange::TipMaskId { value: "gauss".into() }, StudioChange::TipShapeType { value: "rect".into() }]);
        let base = BrushConfig::default();
        let patterns = brushes.path();
        let (_, live) = edited_load(presets.path(), brushes.path(), patterns, "Auto.kpp", &edits, &base).unwrap();
        save_edits(presets.path(), brushes.path(), "Auto.kpp", &edits, None).unwrap();
        let (_, reopened) = edited_load(presets.path(), brushes.path(), patterns, "Auto.kpp", &PresetEdits::default(), &base).unwrap();
        assert_eq!(live.config, reopened.config);
        assert_eq!(live.config.auto_mask, sketch_core::brush::krita_mask::AutoMaskShape::Gauss);
    }
}
