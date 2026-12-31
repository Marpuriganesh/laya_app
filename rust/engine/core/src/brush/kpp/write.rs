//! Writes only the settings that changed back into the preset XML.

use super::KppError;
use super::settings::{CurveOption, ImageTipAttributes, KppSettings, OptionKind, Sensor, Texture, Tip, TipShape};
use super::splice::{Editor, escape, param_text, parse_xml};
use roxmltree::Document;

pub(super) fn apply_changes(
    xml: &str,
    document: &Document,
    old: &KppSettings,
    new: &KppSettings,
) -> Result<String, KppError> {
    let mut editor = Editor::new(xml, document);
    if new.name != old.name {
        editor.set_root_attribute("name", &new.name);
    }
    if new.airbrush != old.airbrush {
        set_flag(&mut editor, "PaintOpSettings/isAirbrushing", new.airbrush)?;
    }
    for (name, before, after) in [
        ("Scattering/AxisX", old.scatter_axis_x, new.scatter_axis_x),
        ("Scattering/AxisY", old.scatter_axis_y, new.scatter_axis_y),
    ] {
        if before != after {
            set_flag(&mut editor, name, after)?;
        }
    }
    if let Some(tip) = new.tip.as_ref().filter(|tip| old.tip.as_ref() != Some(*tip)) {
        write_tip(&mut editor, param_text(document, "brush_definition"), old.tip.as_ref(), tip)?;
        write_tip_file_names(&mut editor, document, old.tip.as_ref(), tip)?;
    }
    for (kind, option) in &new.options {
        if old.option(*kind) != Some(option) {
            write_option(&mut editor, *kind, old.option(*kind), option)?;
        }
    }
    if let Some(texture) = new.texture.as_ref() {
        write_texture(&mut editor, old.texture.as_ref(), texture)?;
    }
    write_precision(&mut editor, old, new)?;
    for (name, before, after) in [
        ("laya_smoothing", &old.laya_smoothing, &new.laya_smoothing),
        ("laya_tags", &old.laya_tags, &new.laya_tags),
    ] {
        if before != after {
            editor.set_param(name, after.as_deref().unwrap_or_default(), false)?;
        }
    }
    Ok(editor.finish())
}

/// Writes the precision level and Auto switch when they changed. Always under Krita's key, never the misspelled one.
fn write_precision(editor: &mut Editor, old: &KppSettings, new: &KppSettings) -> Result<(), KppError> {
    if let Some(level) = new.precision_level.filter(|level| old.precision_level != Some(*level)) {
        editor.set_param("KisPrecisionOption/precisionLevel", &level.to_string(), true)?;
    }
    if let Some(auto) = new.precision_auto.filter(|auto| old.precision_auto != Some(*auto)) {
        set_flag(editor, "KisPrecisionOption/AutoPrecisionEnabled", auto)?;
    }
    Ok(())
}

fn set_flag(editor: &mut Editor, name: &str, value: bool) -> Result<(), KppError> {
    editor.set_param(name, &value.to_string(), true)
}

/// Writes a number, ignoring NaN and infinity so they never reach the file.
fn set_number(editor: &mut Editor, name: &str, value: f32) -> Result<(), KppError> {
    if !value.is_finite() {
        return Ok(());
    }
    editor.set_param(name, &value.to_string(), true)
}

/// Edits the existing `<Brush>` when the tip kind is unchanged, keeping its other
/// attributes; otherwise builds a new one.
fn write_tip(
    editor: &mut Editor,
    existing: Option<String>,
    old: Option<&Tip>,
    new: &Tip,
) -> Result<(), KppError> {
    let same_kind = old.filter(|old| std::mem::discriminant(&old.shape) == std::mem::discriminant(&new.shape));
    let definition = match (existing, same_kind) {
        (Some(definition), Some(old)) => edit_tip(&definition, old, new)?,
        _ => build_tip(new),
    };
    editor.set_param("brush_definition", &definition, false)
}

/// Points the masking-brush file references at a new predefined tip file, the way Krita names the tip it embeds.
/// Only the references the preset already has are rewritten; nothing is added to a file that never had them.
fn write_tip_file_names(editor: &mut Editor, document: &Document, old: Option<&Tip>, new: &Tip) -> Result<(), KppError> {
    let TipShape::Predefined { filename: new_name, .. } = &new.shape else {
        return Ok(());
    };
    let old_name = match old.map(|tip| &tip.shape) {
        Some(TipShape::Predefined { filename, .. }) => Some(filename.as_str()),
        _ => None,
    };
    if old_name == Some(new_name.as_str()) {
        return Ok(());
    }
    if param_text(document, "MaskingBrush/Preset/requiredBrushFile").is_some() {
        editor.set_param("MaskingBrush/Preset/requiredBrushFile", new_name, false)?;
    }
    if let Some(list) = param_text(document, "MaskingBrush/Preset/requiredBrushFilesList") {
        editor.set_param("MaskingBrush/Preset/requiredBrushFilesList", &retarget_file_list(&list, old_name, new_name), false)?;
    }
    Ok(())
}

/// The comma-separated file list with `old` replaced by `new`. `new` is added when the list does not have it.
fn retarget_file_list(list: &str, old: Option<&str>, new: &str) -> String {
    let mut names: Vec<String> = list
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| if Some(name) == old { new.to_string() } else { name.to_string() })
        .collect();
    if !names.iter().any(|name| name == new) {
        names.push(new.to_string());
    }
    names.join(",")
}

fn tip_attributes(tip: &Tip) -> Vec<(&'static str, &'static str, String)> {
    let mut attributes = Vec::new();
    // With auto spacing the stored `spacing` is the coefficient, so it is written as `autoSpacingCoeff`.
    let spacing_name = if tip.auto_spacing { "autoSpacingCoeff" } else { "spacing" };
    attributes.push(("Brush", "useAutoSpacing", u8::from(tip.auto_spacing).to_string()));
    for (name, value) in [(spacing_name, tip.spacing), ("angle", tip.angle), ("density", tip.density), ("randomness", tip.randomness)] {
        push_number(&mut attributes, "Brush", name, value);
    }
    match &tip.shape {
        TipShape::Auto { diameter, ratio, hfade, vfade, mask_id, shape_type, antialias, spikes } => {
            for (name, value) in [("diameter", diameter), ("ratio", ratio), ("hfade", hfade), ("vfade", vfade), ("spikes", spikes)] {
                push_number(&mut attributes, "MaskGenerator", name, *value);
            }
            attributes.push(("MaskGenerator", "type", shape_type.clone()));
            attributes.push(("MaskGenerator", "id", mask_id.clone()));
            attributes.push(("MaskGenerator", "antialiasEdges", u8::from(*antialias).to_string()));
        }
        TipShape::Predefined { brush_type, filename, scale, image } => {
            attributes.push(("Brush", "type", brush_type.clone()));
            attributes.push(("Brush", "filename", filename.clone()));
            push_number(&mut attributes, "Brush", "scale", *scale);
            push_image_attributes(&mut attributes, image);
        }
    }
    attributes
}

/// The image-tip attributes of a predefined `<Brush>`. Booleans are written as `1` or `0`, as Krita writes them.
fn push_image_attributes(attributes: &mut Vec<(&'static str, &'static str, String)>, image: &ImageTipAttributes) {
    attributes.push(("Brush", "ColorAsMask", u8::from(image.color_as_mask).to_string()));
    attributes.push(("Brush", "brushApplication", image.brush_application.to_string()));
    push_number(attributes, "Brush", "BrightnessAdjustment", image.brightness);
    push_number(attributes, "Brush", "ContrastAdjustment", image.contrast);
    push_number(attributes, "Brush", "AdjustmentMidPoint", image.adjustment_midpoint);
}

/// Adds a number unless it is NaN or infinite, so those never reach the file.
fn push_number(attributes: &mut Vec<(&'static str, &'static str, String)>, tag: &'static str, name: &'static str, value: f32) {
    if value.is_finite() {
        attributes.push((tag, name, value.to_string()));
    }
}

/// Sets only the attributes that differ, so the others keep their original text.
fn edit_tip(definition: &str, old: &Tip, new: &Tip) -> Result<String, KppError> {
    let document = parse_xml(definition)?;
    let mut editor = Editor::new(definition, &document);
    let before = tip_attributes(old);
    for attribute in tip_attributes(new).iter().filter(|attribute| !before.contains(attribute)) {
        let (tag, name, value) = attribute;
        editor.set_element_attribute(tag, name, value);
    }
    Ok(editor.finish())
}

fn build_tip(tip: &Tip) -> String {
    let attributes = |wanted: &str| -> String {
        tip_attributes(tip)
            .iter()
            .filter(|(tag, _, _)| *tag == wanted)
            .map(|(_, name, value)| format!(" {name}=\"{}\"", escape(value)))
            .collect()
    };
    match tip.shape {
        // The MaskGenerator attributes already carry `type`, `id` and `antialiasEdges`.
        TipShape::Auto { .. } => format!(
            "<Brush type=\"auto_brush\" BrushVersion=\"2\"{}><MaskGenerator{}/></Brush>",
            attributes("Brush"),
            attributes("MaskGenerator")
        ),
        TipShape::Predefined { .. } => format!("<Brush BrushVersion=\"2\"{}/>", attributes("Brush")),
    }
}

fn write_option(
    editor: &mut Editor,
    kind: OptionKind,
    old: Option<&CurveOption>,
    new: &CurveOption,
) -> Result<(), KppError> {
    let prefix = kind.prefix();
    if old.map(|old| old.checked) != Some(new.checked) {
        set_flag(editor, &format!("Pressure{prefix}"), new.checked)?;
    }
    if old.map(|old| old.use_curve) != Some(new.use_curve) {
        set_flag(editor, &format!("{prefix}UseCurve"), new.use_curve)?;
    }
    if old.map(|old| old.strength) != Some(new.strength) {
        set_number(editor, &format!("{prefix}Value"), new.strength)?;
    }
    if old.map(|old| old.mode) != Some(new.mode) {
        set_number(editor, &format!("{prefix}curveMode"), f32::from(new.mode.min(4)))?;
    }
    if old.map(|old| &old.sensors) != Some(&new.sensors) {
        // Each sensor gets its own curve, so the shared curve must be switched off.
        editor.set_param(&format!("{prefix}Sensor"), &build_sensors(&new.sensors), false)?;
        set_flag(editor, &format!("{prefix}UseSameCurve"), false)?;
    }
    Ok(())
}

fn build_sensors(sensors: &[Sensor]) -> String {
    let body = |sensor: &Sensor| -> String {
        if sensor.curve.is_empty() {
            return String::new();
        }
        let points: String = sensor
            .curve
            .iter()
            .filter(|point| point.input.is_finite() && point.output.is_finite())
            .map(|point| {
                format!("{},{},{};", point.input.clamp(0.0, 1.0), point.output.clamp(0.0, 1.0), u8::from(point.is_corner))
            })
            .collect();
        format!("<curve>{points}</curve>")
    };
    let inner = match sensors {
        [only] => return format!("<!DOCTYPE params><params{}>{}</params>", sensor_attributes(only), body(only)),
        many => many
            .iter()
            .map(|sensor| format!("<ChildSensor{}>{}</ChildSensor>", sensor_attributes(sensor), body(sensor)))
            .collect::<String>(),
    };
    format!("<!DOCTYPE params><params id=\"sensorslist\">{inner}</params>")
}

/// The `id` attribute of a sensor element, plus Krita's `angleOffset` for a drawing-angle sensor.
fn sensor_attributes(sensor: &Sensor) -> String {
    let id = format!(" id=\"{}\"", escape(&sensor.id));
    if sensor.id == "drawingangle" {
        format!("{id} angleOffset=\"{}\"", sensor.angle_offset_deg)
    } else {
        id
    }
}

fn write_texture(editor: &mut Editor, old: Option<&Texture>, new: &Texture) -> Result<(), KppError> {
    if old.map(|old| old.enabled) != Some(new.enabled) {
        set_flag(editor, "Texture/Pattern/Enabled", new.enabled)?;
    }
    if old.map(|old| &old.pattern_file) != Some(&new.pattern_file) {
        editor.set_param("Texture/Pattern/PatternFileName", &new.pattern_file, false)?;
    }
    if let Some(md5) = new.pattern_md5.as_ref().filter(|md5| old.and_then(|old| old.pattern_md5.as_ref()) != Some(md5)) {
        editor.set_typed_param("Texture/Pattern/PatternMD5", "bytearray", md5)?;
    }
    for (name, before, after) in [
        ("Texture/Pattern/Scale", old.map(|old| old.scale), new.scale),
        ("Texture/Pattern/Brightness", old.map(|old| old.brightness), new.brightness),
        ("Texture/Pattern/Contrast", old.map(|old| old.contrast), new.contrast),
        ("Texture/Pattern/TexturingMode", old.map(|old| f32::from(old.mode)), f32::from(new.mode)),
        ("Texture/Pattern/OffsetX", old.map(|old| old.offset_x as f32), new.offset_x as f32),
        ("Texture/Pattern/OffsetY", old.map(|old| old.offset_y as f32), new.offset_y as f32),
        ("Texture/Pattern/NeutralPoint", old.map(|old| old.neutral_point), new.neutral_point),
        ("Texture/Pattern/CutoffLeft", old.map(|old| old.cutoff_left), new.cutoff_left),
        ("Texture/Pattern/CutoffRight", old.map(|old| old.cutoff_right), new.cutoff_right),
        ("Texture/Pattern/CutoffPolicy", old.map(|old| f32::from(old.cutoff_policy)), f32::from(new.cutoff_policy)),
    ] {
        if before != Some(after) {
            set_number(editor, name, after)?;
        }
    }
    for (name, before, after) in [
        ("Texture/Pattern/Invert", old.map(|old| old.invert), new.invert),
        ("Texture/Pattern/isRandomOffsetX", old.map(|old| old.random_offset_x), new.random_offset_x),
        ("Texture/Pattern/isRandomOffsetY", old.map(|old| old.random_offset_y), new.random_offset_y),
        ("Texture/Pattern/UseSoftTexturing", old.map(|old| old.use_soft_texturing), new.use_soft_texturing),
        ("Texture/Pattern/AutoInvertOnErase", old.map(|old| old.auto_invert_on_erase), new.auto_invert_on_erase),
    ] {
        if before != Some(after) {
            set_flag(editor, name, after)?;
        }
    }
    Ok(())
}
