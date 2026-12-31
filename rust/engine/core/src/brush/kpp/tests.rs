use super::*;

const XML: &str = concat!(
    "<Preset name=\"Ink\" paintopid=\"paintbrush\">",
    "<param name=\"UnknownThing\" type=\"string\"><![CDATA[keep <me> & me]]></param>",
    "<param name=\"brush_definition\" type=\"string\"><![CDATA[<Brush type=\"auto_brush\" spacing=\"0.1\" angle=\"0\" density=\"1\"><MaskGenerator diameter=\"5\" ratio=\"1\" hfade=\"1\" vfade=\"1\" spikes=\"2\"/></Brush>]]></param>",
    "<param name=\"PressureSize\" type=\"internal\">true</param>",
    "<param name=\"SizeUseCurve\" type=\"internal\">true</param>",
    "<param name=\"SizeUseSameCurve\" type=\"internal\">true</param>",
    "<param name=\"SizeValue\" type=\"internal\">1</param>",
    "<param name=\"SizecommonCurve\" type=\"string\"><![CDATA[0,0.25;1,1;]]></param>",
    "<param name=\"SizeSensor\" type=\"string\"><![CDATA[<!DOCTYPE params> <params id=\"pressure\"/> ]]></param>",
    "<param name=\"OpacityValue\" type=\"internal\">0.8</param>",
    "</Preset>",
);

fn kpp(chunk_type: &[u8; 4], xml: impl AsRef<[u8]>) -> Vec<u8> {
    let xml = xml.as_ref();
    let mut data = b"preset\0".to_vec();
    if chunk_type == b"zTXt" {
        use std::io::Write;
        data.push(0);
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(xml).unwrap();
        data.extend(encoder.finish().unwrap());
    } else {
        data.extend_from_slice(xml);
    }
    let mut bytes = vec![137, 80, 78, 71, 13, 10, 26, 10];
    png::append_chunk(&mut bytes, chunk_type, &data);
    png::append_chunk(&mut bytes, b"IEND", &[]);
    bytes
}

fn load() -> KppDocument {
    KppDocument::parse(&kpp(b"zTXt", XML)).unwrap()
}

#[test]
fn reads_tip_and_options() {
    let settings = load().settings().unwrap();
    assert_eq!(settings.name, "Ink");
    let tip = settings.tip.clone().unwrap();
    assert_eq!(tip.shape, TipShape::Auto { diameter: 5.0, ratio: 1.0, hfade: 1.0, vfade: 1.0, mask_id: "default".into(), shape_type: "circle".into(), antialias: false, spikes: 2.0 });
    assert_eq!(tip.spacing, 0.1);
    let size = settings.option(OptionKind::Size).unwrap();
    assert!(size.checked && size.use_curve);
    assert_eq!(size.sensors[0].curve, vec![CurvePoint::new(0.0, 0.25), CurvePoint::new(1.0, 1.0)]);
    assert_eq!(settings.option(OptionKind::Opacity).unwrap().strength, 0.8);
    assert!(settings.option(OptionKind::Flow).is_none());
}

#[test]
fn unchanged_settings_keep_the_original_bytes() {
    for chunk_type in [b"tEXt", b"zTXt"] {
        let bytes = kpp(chunk_type, XML);
        let mut document = KppDocument::parse(&bytes).unwrap();
        let settings = document.settings().unwrap();
        document.apply(&settings).unwrap();
        assert_eq!(document.to_bytes(), bytes);
    }
}

#[test]
fn changing_one_value_changes_only_that_value() {
    let mut document = load();
    let mut settings = document.settings().unwrap();
    settings.options.iter_mut().find(|(kind, _)| *kind == OptionKind::Opacity).unwrap().1.strength = 0.5;
    document.apply(&settings).unwrap();
    assert_eq!(document.xml(), XML.replace(">0.8<", ">0.5<"));
    let reloaded = KppDocument::parse(&document.to_bytes()).unwrap();
    assert_eq!(reloaded.settings().unwrap(), settings);
}

#[test]
fn every_edit_survives_a_reload_and_keeps_unknown_data() {
    let mut document = load();
    let mut settings = document.settings().unwrap();
    settings.name = "My \"Ink\" & <co>".into();
    settings.airbrush = true;
    let tip = settings.tip.as_mut().unwrap();
    tip.spacing = 0.25;
    tip.shape = TipShape::Auto { diameter: 40.0, ratio: 0.5, hfade: 0.3, vfade: 0.3, mask_id: "default".into(), shape_type: "circle".into(), antialias: true, spikes: 2.0 };
    let size = &mut settings.options[0].1;
    size.mode = 2;
    size.sensors = vec![
        Sensor { id: "pressure".into(), curve: vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 0.5)], angle_offset_deg: 0.0 },
        Sensor { id: "fuzzy".into(), curve: Vec::new(), angle_offset_deg: 0.0 },
    ];
    settings.laya_smoothing = Some("{\"windowMs\":100}".into());
    settings.laya_tags = Some("Inking,]]>odd".into());
    document.apply(&settings).unwrap();

    let reloaded = KppDocument::parse(&document.to_bytes()).unwrap();
    assert_eq!(reloaded.settings().unwrap(), settings);
    assert!(reloaded.xml().contains("<![CDATA[keep <me> & me]]>"));
    assert!(reloaded.xml().contains("density=&quot;1&quot;") || reloaded.xml().contains("density=\"1\""));
}

#[test]
fn switching_to_a_predefined_tip_builds_a_new_definition() {
    let mut document = load();
    let mut settings = document.settings().unwrap();
    settings.tip.as_mut().unwrap().shape = TipShape::Predefined {
        brush_type: "gbr_brush".into(),
        filename: "chalk & more.gbr".into(),
        scale: 0.5,
        image: ImageTipAttributes::default(),
    };
    document.apply(&settings).unwrap();
    assert_eq!(document.settings().unwrap(), settings);
}

#[test]
fn zero_negative_and_non_finite_values_are_clamped_or_ignored() {
    let xml = XML
        .replace("diameter=\"5\"", "diameter=\"-3\"")
        .replace("spacing=\"0.1\"", "spacing=\"NaN\"")
        .replace("hfade=\"1\"", "hfade=\"7\"");
    let mut document = KppDocument::parse(&kpp(b"tEXt", &xml)).unwrap();
    let mut settings = document.settings().unwrap();
    let tip = settings.tip.clone().unwrap();
    assert_eq!(tip.shape, TipShape::Auto { diameter: 0.01, ratio: 1.0, hfade: 1.0, vfade: 1.0, mask_id: "default".into(), shape_type: "circle".into(), antialias: false, spikes: 2.0 });
    assert_eq!(tip.spacing, 0.1);

    settings.options[0].1.strength = f32::NAN;
    document.apply(&settings).unwrap();
    assert!(document.xml().contains("name=\"SizeValue\" type=\"internal\">1<"));
}

#[test]
fn damaged_input_returns_errors() {
    let good = kpp(b"zTXt", XML);
    assert_eq!(KppDocument::parse(b"").unwrap_err(), KppError::NotPng);
    assert_eq!(KppDocument::parse(b"GIF89a").unwrap_err(), KppError::NotPng);
    assert_eq!(KppDocument::parse(&good[..40]).unwrap_err(), KppError::Truncated);
    assert_eq!(KppDocument::parse(&good[..8]).unwrap_err(), KppError::MissingPreset);
    assert!(matches!(KppDocument::parse(&kpp(b"tEXt", "<Preset")), Err(KppError::BadXml(_))));
    let mut huge_length = good.clone();
    huge_length[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(KppDocument::parse(&huge_length).unwrap_err(), KppError::Truncated);
}

/// `XML` renamed to `Silkeslør`, with `ø` as the single Latin-1 byte 0xF8.
fn latin1_xml() -> Vec<u8> {
    let xml = XML.replace("name=\"Ink\"", "name=\"Silkesl?r\"");
    let mut bytes = xml.into_bytes();
    let placeholder = bytes.iter().position(|&byte| byte == b'?').unwrap();
    bytes[placeholder] = 0xF8;
    bytes
}

#[test]
fn invalid_utf8_loads_and_keeps_its_original_bytes() {
    for chunk_type in [b"tEXt", b"zTXt"] {
        let bytes = kpp(chunk_type, latin1_xml());
        let mut document = KppDocument::parse(&bytes).unwrap();
        let mut settings = document.settings().unwrap();
        assert_eq!(settings.name, "Silkeslør");
        document.apply(&settings).unwrap();
        assert_eq!(document.to_bytes(), bytes);

        // Editing another value must leave the raw byte as it was.
        settings.options[0].1.strength = 0.5;
        document.apply(&settings).unwrap();
        let expected = latin1_xml();
        let position = expected.windows(16).position(|window| window.starts_with(b"\"SizeValue\"")).unwrap();
        let mut expected = expected;
        let value = position + expected[position..].iter().position(|&byte| byte == b'>').unwrap() + 1;
        assert_eq!(expected[value], b'1');
        expected.splice(value..=value, *b"0.5");
        assert_eq!(document.to_bytes(), kpp(chunk_type, expected));
    }
}

#[test]
fn renaming_replaces_the_invalid_bytes_with_utf8() {
    let mut document = KppDocument::parse(&kpp(b"tEXt", latin1_xml())).unwrap();
    let mut settings = document.settings().unwrap();
    settings.name = "Rå silke".into();
    document.apply(&settings).unwrap();
    assert_eq!(document.to_bytes(), kpp(b"tEXt", XML.replace("name=\"Ink\"", "name=\"Rå silke\"")));
}

#[test]
fn several_new_params_are_all_appended() {
    let mut document = load();
    let mut settings = document.settings().unwrap();
    settings.airbrush = true;
    settings.laya_smoothing = Some("{}".into());
    settings.laya_tags = Some("Ink".into());
    document.apply(&settings).unwrap();
    assert_eq!(document.settings().unwrap(), settings);
    assert!(document.xml().ends_with("Ink]]></param></Preset>"));
}

#[test]
fn reserved_private_use_characters_are_rejected() {
    let xml = XML.replace("name=\"Ink\"", "name=\"\u{10FF80}\"");
    assert!(matches!(KppDocument::parse(&kpp(b"tEXt", &xml)), Err(KppError::BadXml(_))));
}

#[test]
fn empty_predefined_tip_strings_are_written() {
    let mut document = load();
    let mut settings = document.settings().unwrap();
    settings.tip.as_mut().unwrap().shape = TipShape::Predefined { brush_type: String::new(), filename: String::new(), scale: 1.0, image: ImageTipAttributes::default() };
    document.apply(&settings).unwrap();
    assert_eq!(document.settings().unwrap(), settings);
}

#[test]
fn line_breaks_and_tabs_in_names_reload_unchanged() {
    let mut document = load();
    let mut settings = document.settings().unwrap();
    settings.name = "Line one\nLine two\tTab\r\nEnd".into();
    document.apply(&settings).unwrap();
    let reloaded = KppDocument::parse(&document.to_bytes()).unwrap();
    assert_eq!(reloaded.settings().unwrap().name, settings.name);
}

/// Opt-in check against real presets:
/// `LAYA_KPP_DIR=<folder> cargo test --manifest-path rust/engine/core/Cargo.toml real_presets -- --ignored`
#[test]
#[ignore = "needs a local folder of Krita presets"]
fn real_presets_parse_and_round_trip() {
    let folder = std::env::var("LAYA_KPP_DIR").expect("set LAYA_KPP_DIR");
    let mut pending = vec![std::path::PathBuf::from(folder)];
    let (mut checked, mut failures) = (0, Vec::new());
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            pending.extend(std::fs::read_dir(&path).unwrap().flatten().map(|entry| entry.path()));
        } else if path.extension().is_some_and(|extension| extension == "kpp") {
            checked += 1;
            if let Err(reason) = round_trip(&std::fs::read(&path).unwrap()) {
                failures.push(format!("{}: {reason}", path.display()));
            }
        }
    }
    println!("checked {checked} presets");
    assert!(failures.is_empty(), "{} failed:\n{}", failures.len(), failures[..failures.len().min(10)].join("\n"));
}

/// Unchanged save is byte identical, and editing every option reloads as written.
fn round_trip(bytes: &[u8]) -> Result<(), String> {
    let mut document = KppDocument::parse(bytes).map_err(|error| error.to_string())?;
    let mut settings = document.settings().map_err(|error| error.to_string())?;
    document.apply(&settings).map_err(|error| error.to_string())?;
    if document.to_bytes() != bytes {
        return Err("unchanged save altered the file".into());
    }
    settings.name.push_str(" edited");
    if let Some(tip) = settings.tip.as_mut() {
        tip.spacing = 0.42;
    }
    for (_, option) in &mut settings.options {
        option.strength = 0.5;
        option.sensors.push(Sensor { id: "speed".into(), curve: vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(1.0, 1.0)], angle_offset_deg: 0.0 });
    }
    document.apply(&settings).map_err(|error| error.to_string())?;
    let reloaded = KppDocument::parse(&document.to_bytes()).map_err(|error| error.to_string())?;
    if reloaded.settings().map_err(|error| error.to_string())? != settings {
        return Err("edited settings did not reload".into());
    }
    Ok(())
}

#[test]
fn drawing_angle_offset_survives_parse_write_parse() {
    // Krita stores angleOffset on the drawingangle sensor element. Writing it back must keep it.
    let mut document = load();
    let mut settings = document.settings().unwrap();
    let rotation = &mut settings.options[0].1;
    rotation.sensors = vec![Sensor { id: "drawingangle".into(), curve: Vec::new(), angle_offset_deg: 90.0 }];
    document.apply(&settings).unwrap();
    assert!(document.xml().contains("angleOffset=\"90\""), "{}", document.xml());
    let reloaded = KppDocument::parse(&document.to_bytes()).unwrap();
    let sensors = &reloaded.settings().unwrap().options[0].1.sensors;
    assert_eq!(sensors[0].id, "drawingangle");
    assert_eq!(sensors[0].angle_offset_deg, 90.0);
}

#[test]
fn corner_flag_survives_parse_write_parse() {
    let mut document = load();
    let mut settings = document.settings().unwrap();
    let size = &mut settings.options[0].1;
    size.sensors = vec![Sensor {
        id: "pressure".into(),
        curve: vec![CurvePoint::new(0.0, 0.0), CurvePoint::corner(0.5, 0.2), CurvePoint::new(1.0, 1.0)],
        angle_offset_deg: 0.0,
    }];
    document.apply(&settings).unwrap();
    assert!(document.xml().contains("0,0,0;0.5,0.2,1;1,1,0;"), "{}", document.xml());

    let reloaded = KppDocument::parse(&document.to_bytes()).unwrap();
    assert_eq!(reloaded.settings().unwrap().options[0].1.sensors[0].curve, settings.options[0].1.sensors[0].curve);
    assert!(reloaded.settings().unwrap().options[0].1.sensors[0].curve[1].is_corner);
}

#[test]
fn unedited_corner_curve_is_kept_in_the_file() {
    let xml = XML.replace("<param name=\"SizecommonCurve\" type=\"string\"><![CDATA[0,0.25;1,1;]]></param>", "<param name=\"SizecommonCurve\" type=\"string\"><![CDATA[0,0.25,0;0.5,0.5,1;1,1,0;]]></param>");
    let document = KppDocument::parse(&kpp(b"zTXt", &xml)).unwrap();
    let settings = document.settings().unwrap();
    assert_eq!(settings.options[0].1.sensors[0].curve[1], CurvePoint::corner(0.5, 0.5));
}

#[test]
fn low_private_use_characters_are_saved_unchanged() {
    let xml = XML.replace("keep <me>", "keep \u{10FF00}");
    let mut document = KppDocument::parse(&kpp(b"tEXt", &xml)).unwrap();
    let mut settings = document.settings().unwrap();
    settings.airbrush = true;
    document.apply(&settings).unwrap();
    assert!(document.to_bytes().windows(4).any(|window| window == "\u{10FF00}".as_bytes()));
}

#[test]
fn opacity_and_flow_are_always_checked_like_krita() {
    // Krita: Opacity and Flow are NotCheckable (KisStandardOptionData.h), so `isChecked` is always true
    // even when the file has no `PressureOpacity` / `PressureFlow` flag.
    let xml = concat!(
        "<Preset name=\"Ink\" paintopid=\"paintbrush\">",
        "<param name=\"OpacityValue\" type=\"internal\">0.8</param>",
        "<param name=\"OpacityUseCurve\" type=\"internal\">true</param>",
        "<param name=\"FlowValue\" type=\"internal\">0.5</param>",
        "<param name=\"FlowUseCurve\" type=\"internal\">true</param>",
        "<param name=\"PressureFlow\" type=\"internal\">false</param>",
        "</Preset>",
    );
    let settings = KppDocument::parse(&kpp(b"zTXt", xml)).unwrap().settings().unwrap();
    assert!(settings.option(OptionKind::Opacity).unwrap().checked);
    assert!(settings.option(OptionKind::Flow).unwrap().checked);
}

#[test]
fn composite_op_erase_is_read_as_eraser() {
    let erase = "<Preset name=\"Eraser\" paintopid=\"paintbrush\"><param name=\"CompositeOp\" type=\"string\"><![CDATA[erase]]></param></Preset>";
    let normal = "<Preset name=\"Ink\" paintopid=\"paintbrush\"><param name=\"CompositeOp\" type=\"string\"><![CDATA[normal]]></param></Preset>";
    assert!(KppDocument::parse(&kpp(b"zTXt", erase)).unwrap().settings().unwrap().erase);
    assert!(!KppDocument::parse(&kpp(b"zTXt", normal)).unwrap().settings().unwrap().erase);
    assert!(!load().settings().unwrap().erase, "a preset without CompositeOp paints");
}

#[test]
fn checkable_options_still_follow_their_flag() {
    let xml = concat!(
        "<Preset name=\"Ink\" paintopid=\"paintbrush\">",
        "<param name=\"SizeValue\" type=\"internal\">1</param>",
        "<param name=\"RotationValue\" type=\"internal\">1</param>",
        "<param name=\"PressureRotation\" type=\"internal\">false</param>",
        "</Preset>",
    );
    let settings = KppDocument::parse(&kpp(b"zTXt", xml)).unwrap().settings().unwrap();
    assert!(!settings.option(OptionKind::Rotation).unwrap().checked);
}

/// Reads the tip spacing from a preset whose `brush_definition` has the given `<Brush>` attributes.
fn tip_spacing_for(brush_attributes: &str) -> f32 {
    let xml = format!(
        "<Preset name=\"T\" paintopid=\"paintbrush\"><param name=\"brush_definition\" type=\"string\"><![CDATA[<Brush type=\"auto_brush\" {brush_attributes}><MaskGenerator diameter=\"3\" ratio=\"1\" hfade=\"1\" vfade=\"1\" spikes=\"2\"/></Brush>]]></param></Preset>"
    );
    KppDocument::parse(&kpp(b"zTXt", xml)).unwrap().settings().unwrap().tip.unwrap().spacing
}

#[test]
fn auto_spacing_uses_coefficient_instead_of_spacing() {
    assert_eq!(tip_spacing_for("useAutoSpacing=\"1\" autoSpacingCoeff=\"0.8\" spacing=\"0.1\""), 0.8);
}

#[test]
fn manual_spacing_ignores_the_coefficient() {
    assert_eq!(tip_spacing_for("useAutoSpacing=\"0\" autoSpacingCoeff=\"0.8\" spacing=\"0.15\""), 0.15);
    assert_eq!(tip_spacing_for("spacing=\"0.15\""), 0.15);
}

#[test]
fn auto_spacing_coefficient_zero_or_negative_is_clamped() {
    assert_eq!(tip_spacing_for("useAutoSpacing=\"1\" autoSpacingCoeff=\"0\""), 0.0);
    assert_eq!(tip_spacing_for("useAutoSpacing=\"1\" autoSpacingCoeff=\"-2\""), 0.0);
    assert_eq!(tip_spacing_for("useAutoSpacing=\"1\""), 1.0);
}

#[test]
fn spikes_density_randomness_and_auto_spacing_are_read() {
    let xml = "<Preset name=\"T\" paintopid=\"paintbrush\"><param name=\"brush_definition\" type=\"string\"><![CDATA[<Brush type=\"auto_brush\" useAutoSpacing=\"1\" autoSpacingCoeff=\"0.7\" density=\"0.4\" randomness=\"0.25\"><MaskGenerator diameter=\"3\" ratio=\"1\" hfade=\"1\" vfade=\"1\" spikes=\"5\"/></Brush>]]></param></Preset>";
    let tip = KppDocument::parse(&kpp(b"zTXt", xml)).unwrap().settings().unwrap().tip.unwrap();
    assert!(tip.auto_spacing);
    assert_eq!(tip.spacing, 0.7);
    assert_eq!((tip.density, tip.randomness), (0.4, 0.25));
    assert!(matches!(tip.shape, TipShape::Auto { spikes, .. } if spikes == 5.0));
}

#[test]
fn missing_or_out_of_range_tip_extras_take_krita_defaults() {
    let tip = tip_from("<Brush type=\"auto_brush\" density=\"7\" randomness=\"-1\"><MaskGenerator diameter=\"3\" spikes=\"1\"/></Brush>");
    assert_eq!((tip.density, tip.randomness), (1.0, 0.0));
    assert!(!tip.auto_spacing);
    assert!(matches!(tip.shape, TipShape::Auto { spikes, .. } if spikes == 2.0));
    let defaults = tip_from("<Brush type=\"auto_brush\"><MaskGenerator diameter=\"3\"/></Brush>");
    assert_eq!((defaults.density, defaults.randomness), (1.0, 0.0));
    assert!(matches!(defaults.shape, TipShape::Auto { spikes, .. } if spikes == 2.0));
}

#[test]
fn auto_spacing_round_trips_as_a_coefficient() {
    let mut document = load();
    let mut settings = document.settings().unwrap();
    let tip = settings.tip.as_mut().unwrap();
    tip.auto_spacing = true;
    tip.spacing = 0.6;
    tip.density = 0.5;
    document.apply(&settings).unwrap();
    let reloaded = KppDocument::parse(&document.to_bytes()).unwrap().settings().unwrap().tip.unwrap();
    assert!(reloaded.auto_spacing);
    assert_eq!(reloaded.spacing, 0.6);
    assert_eq!(reloaded.density, 0.5);
}

/// Parses a preset whose `brush_definition` is the given `<Brush>` XML and returns its tip.
fn tip_from(brush: &str) -> Tip {
    let xml = format!("<Preset name=\"T\" paintopid=\"paintbrush\"><param name=\"brush_definition\" type=\"string\"><![CDATA[{brush}]]></param></Preset>");
    KppDocument::parse(&kpp(b"zTXt", &xml)).unwrap().settings().unwrap().tip.unwrap()
}

/// Reads both spacing values from a preset whose `brush_definition` has the given `<Brush>` attributes.
fn spacing_pair_for(brush_attributes: &str) -> SpacingPair {
    let xml = format!(
        "<Preset name=\"T\" paintopid=\"paintbrush\"><param name=\"brush_definition\" type=\"string\"><![CDATA[<Brush type=\"auto_brush\" {brush_attributes}><MaskGenerator diameter=\"3\" ratio=\"1\" hfade=\"1\" vfade=\"1\" spikes=\"2\"/></Brush>]]></param></Preset>"
    );
    KppDocument::parse(&kpp(b"zTXt", xml)).unwrap().spacing_pair()
}

#[test]
fn spacing_pair_keeps_both_values_whichever_is_in_use() {
    assert_eq!(spacing_pair_for("useAutoSpacing=\"1\" autoSpacingCoeff=\"2.5\" spacing=\"0.3\""), SpacingPair { fixed: 0.3, auto_coeff: 2.5 });
    assert_eq!(spacing_pair_for("useAutoSpacing=\"0\" autoSpacingCoeff=\"2.5\" spacing=\"0.3\""), SpacingPair { fixed: 0.3, auto_coeff: 2.5 });
}

#[test]
fn spacing_pair_missing_or_negative_values_fall_back_or_clamp_to_zero() {
    assert_eq!(spacing_pair_for("useAutoSpacing=\"1\""), SpacingPair::default());
    assert_eq!(spacing_pair_for("spacing=\"-2\" autoSpacingCoeff=\"-1\"").fixed, 0.0);
    assert_eq!(spacing_pair_for("spacing=\"-2\" autoSpacingCoeff=\"-1\"").auto_coeff, 0.0);
}

#[test]
fn square_shape_and_gaussian_mask_are_written_and_read_back() {
    let mut document = load();
    let mut settings = document.settings().unwrap();
    settings.tip.as_mut().unwrap().shape = TipShape::Auto {
        diameter: 5.0,
        ratio: 0.5,
        hfade: 0.25,
        vfade: 0.25,
        mask_id: "gauss".into(),
        shape_type: "rect".into(),
        antialias: false,
        spikes: 2.0,
    };
    document.apply(&settings).unwrap();
    let reloaded = KppDocument::parse(&document.to_bytes()).unwrap();
    assert_eq!(reloaded.settings().unwrap().tip, settings.tip);
    let xml = roxmltree::Document::parse(reloaded.xml()).unwrap();
    let definition = super::splice::param_text(&xml, "brush_definition").unwrap();
    let definition = roxmltree::Document::parse(&definition).unwrap();
    let mask = definition.root_element().first_element_child().unwrap();
    assert_eq!(mask.attribute("type"), Some("rect"));
    assert_eq!(mask.attribute("id"), Some("gauss"));
}

/// A predefined-tip preset: the XML of `XML` with an image tip instead of the auto tip.
fn image_tip_xml(attributes: &str) -> String {
    XML.replace(
        "<Brush type=\"auto_brush\" spacing=\"0.1\" angle=\"0\" density=\"1\"><MaskGenerator diameter=\"5\" ratio=\"1\" hfade=\"1\" vfade=\"1\" spikes=\"2\"/></Brush>",
        &format!("<Brush type=\"img\" filename=\"chalk.gbr\" scale=\"0.5\" spacing=\"0.1\" angle=\"0\" density=\"1\" randomness=\"0\"{attributes}/>"),
    )
}

#[test]
fn image_tip_attributes_are_read_with_krita_defaults_when_missing() {
    let document = KppDocument::parse(&kpp(b"zTXt", image_tip_xml(""))).unwrap();
    let TipShape::Predefined { image, .. } = document.settings().unwrap().tip.unwrap().shape else { panic!("image tip") };
    assert_eq!(image, ImageTipAttributes::default());
}

#[test]
fn image_tip_attributes_are_read_from_the_brush_element() {
    let attributes = " ColorAsMask=\"1\" brushApplication=\"0\" BrightnessAdjustment=\"-0.25\" ContrastAdjustment=\"1.5\" AdjustmentMidPoint=\"100\"";
    let document = KppDocument::parse(&kpp(b"zTXt", image_tip_xml(attributes))).unwrap();
    let TipShape::Predefined { image, .. } = document.settings().unwrap().tip.unwrap().shape else { panic!("image tip") };
    assert_eq!(image, ImageTipAttributes { color_as_mask: true, brush_application: 0, brightness: -0.25, contrast: 1.5, adjustment_midpoint: 100.0 });
}

#[test]
fn each_image_tip_attribute_is_set_saved_and_reopened() {
    let edits: Vec<Box<dyn Fn(&mut ImageTipAttributes)>> = vec![
        Box::new(|image| image.color_as_mask = true),
        Box::new(|image| image.brush_application = 0),
        Box::new(|image| image.brightness = 0.4),
        Box::new(|image| image.contrast = 0.5),
        Box::new(|image| image.adjustment_midpoint = 60.0),
    ];
    for edit in edits {
        let mut document = KppDocument::parse(&kpp(b"zTXt", image_tip_xml(""))).unwrap();
        let mut settings = document.settings().unwrap();
        let TipShape::Predefined { image, .. } = &mut settings.tip.as_mut().unwrap().shape else { panic!("image tip") };
        edit(image);
        let expected = settings.tip.clone();
        document.apply(&settings).unwrap();
        let reloaded = KppDocument::parse(&document.to_bytes()).unwrap().settings().unwrap();
        assert_eq!(reloaded.tip, expected);
    }
}

#[test]
fn unchanged_image_attributes_keep_their_text_in_the_file() {
    let attributes = " BrightnessAdjustment=\"-0.250\"";
    let mut document = KppDocument::parse(&kpp(b"zTXt", image_tip_xml(attributes))).unwrap();
    let mut settings = document.settings().unwrap();
    settings.tip.as_mut().unwrap().angle = 0.5;
    document.apply(&settings).unwrap();
    assert!(document.xml().contains("BrightnessAdjustment=\"-0.250\""), "only the changed angle is written");
}

#[test]
fn precision_level_and_auto_are_set_saved_and_reopened() {
    let mut document = load();
    let mut settings = document.settings().unwrap();
    assert_eq!((settings.precision_level, settings.precision_auto), (None, None));
    settings.precision_level = Some(3);
    settings.precision_auto = Some(true);
    document.apply(&settings).unwrap();
    let reloaded = KppDocument::parse(&document.to_bytes()).unwrap().settings().unwrap();
    assert_eq!((reloaded.precision_level, reloaded.precision_auto), (Some(3), Some(true)));
    assert!(document.xml().contains("KisPrecisionOption/precisionLevel"));
}

#[test]
fn precision_reads_the_misspelled_key_and_writes_krita_s_key() {
    let xml = XML.replace("</Preset>", "<param name=\"KisPresisionOption/precisionLevel\" type=\"string\"><![CDATA[5]]></param></Preset>");
    let mut document = KppDocument::parse(&kpp(b"zTXt", xml)).unwrap();
    let mut settings = document.settings().unwrap();
    assert_eq!(settings.precision_level, Some(5));
    settings.precision_level = Some(2);
    document.apply(&settings).unwrap();
    let reloaded = KppDocument::parse(&document.to_bytes()).unwrap().settings().unwrap();
    assert_eq!(reloaded.precision_level, Some(2));
}

/// A real Krita preset (Ink Pro Artist `inkP 20 Flat Brush.kpp`) with non-default BrightnessAdjustment and
/// ContrastAdjustment. Skipped when the bundle is not in the checkout.
#[test]
fn real_file_image_tip_brightness_and_contrast_are_read() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test-brushes/_sweep/bundles/Ink_Pro_Artist/paintoppresets/inkP 20 Flat Brush.kpp");
    let Ok(bytes) = std::fs::read(&path) else {
        eprintln!("skipped: {} not found", path.display());
        return;
    };
    let settings = KppDocument::parse(&bytes).unwrap().settings().unwrap();
    let TipShape::Predefined { image, .. } = settings.tip.unwrap().shape else { panic!("gbr tip") };
    assert_eq!(image.brightness, 0.08);
    assert_eq!(image.contrast, 0.12);
    assert_eq!(image.adjustment_midpoint, 127.0);
    assert!(image.color_as_mask);
    assert_eq!(image.brush_application, 0);
}
