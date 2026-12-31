//! Preset XML -> [`KppSettings`].

use super::settings::{CurveOption, CurvePoint, ImageTipAttributes, KppSettings, OptionKind, Sensor, SpacingPair, Texture, Tip, TipShape};
use super::splice::{param_text, parse_xml};
use super::text::display;
use roxmltree::{Document, Node};

pub(super) fn read_settings(document: &Document) -> KppSettings {
    let root = document.root_element();
    let options = OptionKind::ALL
        .into_iter()
        .filter_map(|kind| Some((kind, read_option(document, kind)?)))
        .collect();
    KppSettings {
        name: display(root.attribute("name").unwrap_or_default()),
        paintop_id: root.attribute("paintopid").unwrap_or_default().to_string(),
        tip: param_text(document, "brush_definition").and_then(|text| read_tip(&text)),
        airbrush: flag(document, "PaintOpSettings/isAirbrushing"),
        erase: param_text(document, "CompositeOp").is_some_and(|text| text == "erase"),
        scatter_axis_x: axis_flag(document, "Scattering/AxisX"),
        scatter_axis_y: axis_flag(document, "Scattering/AxisY"),
        options,
        texture: read_texture(document),
        paint_op_action: param_text(document, "PaintOpAction").and_then(|text| text.parse::<i32>().ok()),
        laya_smoothing: param_text(document, "laya_smoothing").map(|text| display(&text)),
        laya_tags: param_text(document, "laya_tags").map(|text| display(&text)),
        precision_level: precision_level(document),
        precision_auto: param_text(document, "KisPrecisionOption/AutoPrecisionEnabled").map(|text| text == "true"),
    }
}

/// `KisPrecisionOption/precisionLevel`. Krita's key is used first; some files misspell it as `KisPresisionOption`.
fn precision_level(document: &Document) -> Option<i32> {
    ["KisPrecisionOption/precisionLevel", "KisPresisionOption/precisionLevel"]
        .into_iter()
        .find_map(|name| param_text(document, name))
        .and_then(|text| text.trim().parse::<i32>().ok())
}

fn flag(document: &Document, name: &str) -> bool {
    param_text(document, name).is_some_and(|text| text == "true")
}

/// Krita `getBool(name, true)` (KisScatterOptionData.cpp:18-19): a missing axis flag is on.
fn axis_flag(document: &Document, name: &str) -> bool {
    param_text(document, name).is_none_or(|text| text == "true")
}

/// Parses a finite number; NaN, infinity and junk count as missing.
fn parse_number(text: &str) -> Option<f32> {
    text.trim().parse::<f32>().ok().filter(|value| value.is_finite())
}

fn number(document: &Document, name: &str, fallback: f32) -> f32 {
    param_text(document, name).and_then(|text| parse_number(&text)).unwrap_or(fallback)
}

fn attribute(node: Node, name: &str, fallback: f32) -> f32 {
    node.attribute(name).and_then(parse_number).unwrap_or(fallback)
}

/// A tip that cannot be parsed is treated as absent and left as it is in the file.
fn read_tip(definition: &str) -> Option<Tip> {
    let document = parse_xml(definition).ok()?;
    let brush = document.root_element();
    let brush_type = brush.attribute("type")?;
    let shape = if brush_type == "auto_brush" {
        let mask = brush.children().find(|node| node.has_tag_name("MaskGenerator"))?;
        TipShape::Auto {
            diameter: attribute(mask, "diameter", 1.0).max(0.01),
            ratio: attribute(mask, "ratio", 1.0).clamp(0.01, 1.0),
            hfade: attribute(mask, "hfade", 1.0).clamp(0.0, 1.0),
            vfade: attribute(mask, "vfade", 1.0).clamp(0.0, 1.0),
            mask_id: mask.attribute("id").unwrap_or("default").to_string(),
            shape_type: mask.attribute("type").unwrap_or("circle").to_string(),
            // Krita `KisMaskGenerator::fromXML` reads `antialiasEdges` with a default of 0.
            antialias: attribute(mask, "antialiasEdges", 0.0) != 0.0,
            spikes: attribute(mask, "spikes", 2.0).max(2.0),
        }
    } else {
        TipShape::Predefined {
            brush_type: brush_type.to_string(),
            filename: display(brush.attribute("filename")?),
            scale: attribute(brush, "scale", 1.0).max(0.001),
            image: read_image_attributes(brush),
        }
    };
    Some(Tip {
        shape,
        spacing: tip_spacing(brush),
        auto_spacing: brush.attribute("useAutoSpacing") == Some("1"),
        angle: attribute(brush, "angle", 0.0),
        density: attribute(brush, "density", 1.0).clamp(0.0, 1.0),
        randomness: attribute(brush, "randomness", 0.0).clamp(0.0, 1.0),
    })
}

/// The image-tip attributes of a predefined `<Brush>`. A missing attribute keeps the default.
fn read_image_attributes(brush: Node) -> ImageTipAttributes {
    let defaults = ImageTipAttributes::default();
    ImageTipAttributes {
        color_as_mask: brush.attribute("ColorAsMask").is_some_and(|text| text == "1" || text == "true"),
        brush_application: attribute(brush, "brushApplication", defaults.brush_application as f32) as i32,
        brightness: attribute(brush, "BrightnessAdjustment", defaults.brightness),
        contrast: attribute(brush, "ContrastAdjustment", defaults.contrast),
        adjustment_midpoint: attribute(brush, "AdjustmentMidPoint", defaults.adjustment_midpoint),
    }
}

/// Reads `spacing` and `autoSpacingCoeff` from the tip definition. A missing value keeps Krita's default.
pub(super) fn read_spacing_pair(document: &Document) -> SpacingPair {
    let defaults = SpacingPair::default();
    let Some(text) = param_text(document, "brush_definition") else { return defaults };
    let Ok(definition) = parse_xml(&text) else { return defaults };
    let brush = definition.root_element();
    SpacingPair {
        fixed: attribute(brush, "spacing", defaults.fixed).max(0.0),
        auto_coeff: attribute(brush, "autoSpacingCoeff", defaults.auto_coeff).max(0.0),
    }
}

/// Spacing as a fraction of the dab size. With `useAutoSpacing="1"` Krita ignores `spacing` and
/// steps `autoSpacingCoeff` times the dab size instead (Krita's auto spacing). Without it, `spacing` is used.
fn tip_spacing(brush: Node) -> f32 {
    if brush.attribute("useAutoSpacing") == Some("1") {
        attribute(brush, "autoSpacingCoeff", 1.0).max(0.0)
    } else {
        attribute(brush, "spacing", 0.1).max(0.0)
    }
}

fn read_option(document: &Document, kind: OptionKind) -> Option<CurveOption> {
    let prefix = kind.prefix();
    let strength_name = format!("{prefix}Value");
    let strength = param_text(document, &strength_name).and_then(|text| parse_number(&text))?;
    let same_curve = flag(document, &format!("{prefix}UseSameCurve"));
    let common = param_text(document, &format!("{prefix}commonCurve")).map(|text| read_curve(&text));
    let mut sensors = param_text(document, &format!("{prefix}Sensor"))
        .map(|text| read_sensors(&text))
        .unwrap_or_default();
    if same_curve {
        for sensor in &mut sensors {
            sensor.curve = common.clone().unwrap_or_default();
        }
    }
    Some(CurveOption {
        // Krita NotCheckable options (Opacity, Flow) are always on; the flag is ignored.
        checked: !kind.is_checkable() || flag(document, &format!("Pressure{prefix}")),
        use_curve: flag(document, &format!("{prefix}UseCurve")),
        strength,
        mode: number(document, &format!("{prefix}curveMode"), 0.0).clamp(0.0, 4.0) as u8,
        sensors,
    })
}

/// Either one `<params id="pressure">` or a `sensorslist` of `<ChildSensor>`s.
fn read_sensors(text: &str) -> Vec<Sensor> {
    let Ok(document) = parse_xml(text) else {
        return Vec::new();
    };
    let root = document.root_element();
    let nodes: Vec<Node> = if root.attribute("id") == Some("sensorslist") {
        root.children().filter(|node| node.has_tag_name("ChildSensor")).collect()
    } else {
        vec![root]
    };
    nodes
        .into_iter()
        .filter_map(|node| {
            let curve = node.children().find(|child| child.has_tag_name("curve"));
            Some(Sensor {
                id: node.attribute("id")?.to_string(),
                curve: curve.and_then(|child| child.text()).map(read_curve).unwrap_or_default(),
                angle_offset_deg: node.attribute("angleOffset").and_then(parse_number).unwrap_or(0.0),
            })
        })
        .collect()
}

/// Krita curve string: `"0,0;0.5,0.25,1;1,1;"`. The optional third field is `is_corner` (1 = corner).
fn read_curve(text: &str) -> Vec<CurvePoint> {
    text.split(';')
        .filter_map(|pair| {
            let mut fields = pair.split(',');
            let input = parse_number(fields.next()?)?;
            let output = parse_number(fields.next()?)?;
            let is_corner = fields.next().and_then(parse_number).is_some_and(|flag| flag != 0.0);
            Some(CurvePoint { input: input.clamp(0.0, 1.0), output: output.clamp(0.0, 1.0), is_corner })
        })
        .collect()
}

fn read_texture(document: &Document) -> Option<Texture> {
    let pattern_file = display(&param_text(document, "Texture/Pattern/PatternFileName")?);
    Some(Texture {
        enabled: flag(document, "Texture/Pattern/Enabled"),
        pattern_file,
        scale: number(document, "Texture/Pattern/Scale", 1.0).max(0.001),
        brightness: number(document, "Texture/Pattern/Brightness", 0.0),
        contrast: number(document, "Texture/Pattern/Contrast", 1.0),
        invert: flag(document, "Texture/Pattern/Invert"),
        mode: number(document, "Texture/Pattern/TexturingMode", 0.0).clamp(0.0, 255.0) as u8,
        offset_x: number(document, "Texture/Pattern/OffsetX", 0.0).round() as i32,
        offset_y: number(document, "Texture/Pattern/OffsetY", 0.0).round() as i32,
        random_offset_x: flag(document, "Texture/Pattern/isRandomOffsetX"),
        random_offset_y: flag(document, "Texture/Pattern/isRandomOffsetY"),
        neutral_point: number(document, "Texture/Pattern/NeutralPoint", 0.5).clamp(0.0, 1.0),
        cutoff_left: number(document, "Texture/Pattern/CutoffLeft", 0.0).clamp(0.0, 255.0),
        cutoff_right: number(document, "Texture/Pattern/CutoffRight", 255.0).clamp(0.0, 255.0),
        cutoff_policy: number(document, "Texture/Pattern/CutoffPolicy", 0.0).clamp(0.0, 255.0) as u8,
        use_soft_texturing: flag(document, "Texture/Pattern/UseSoftTexturing"),
        auto_invert_on_erase: flag(document, "Texture/Pattern/AutoInvertOnErase"),
        pattern_md5: param_text(document, "Texture/Pattern/PatternMD5").filter(|text| !text.is_empty()),
    })
}

#[cfg(test)]
mod curve_tests {
    use super::read_curve;
    use crate::brush::kpp::CurvePoint;

    #[test]
    fn read_curve_keeps_the_corner_flag_per_point() {
        assert_eq!(read_curve("0.1,0.2,0;0.5,0.6,1;0.9,1,0"), vec![CurvePoint::new(0.1, 0.2), CurvePoint::corner(0.5, 0.6), CurvePoint::new(0.9, 1.0)]);
    }

    #[test]
    fn read_curve_treats_a_missing_corner_field_as_smooth() {
        assert_eq!(read_curve("0,0;0.5,0.25;"), vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(0.5, 0.25)]);
    }

    #[test]
    fn read_curve_keeps_first_point_right_of_zero_and_drops_bad_pairs() {
        assert_eq!(read_curve("0.2,0.5;bad;0.8,0.9;"), vec![CurvePoint::new(0.2, 0.5), CurvePoint::new(0.8, 0.9)]);
    }

    #[test]
    fn read_curve_clamps_out_of_range_values_and_keeps_the_corner() {
        assert_eq!(read_curve("-1,2,1"), vec![CurvePoint::corner(0.0, 1.0)]);
    }
}
