//! Maps unsaved Studio edits onto a preset's settings (for saving) and onto the live engine config.
//! Only the four edited fields change; every other setting keeps its value.

use crate::preset_apply::{option_mut, set_base_size};
use crate::preset_commands::predefined_tip_width;
use crate::preset_store;
use crate::studio_session::{PresetEdits, SpacingEdit};
use sketch_core::brush::kpp::{KppSettings, OptionKind, Tip, TipShape};
use sketch_core::brush::BrushConfig;
use std::path::Path;

/// Writes the unsaved `edits` into `settings`. A size edit on a predefined tip needs the tip image width.
pub fn apply_edits(settings: &mut KppSettings, edits: &PresetEdits, tip_width: Option<u32>) -> Result<(), String> {
    if let Some(size) = edits.size {
        set_size(settings, size, tip_width)?;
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
    Ok(())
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

/// Writes the unsaved `edits` into the engine config. Only the edited fields change.
pub fn apply_edits_to_config(config: &mut BrushConfig, edits: &PresetEdits) {
    if let Some(size) = edits.size {
        config.diameter = size;
    }
    if let Some(opacity) = edits.opacity {
        config.opacity = opacity;
    }
    if let Some(flow) = edits.flow {
        config.flow = flow;
    }
    if let Some(spacing) = edits.spacing {
        config.spacing = spacing.value;
        config.auto_spacing = spacing.auto;
    }
}

/// The four values of `config` as edits, so the engine can be set back to a saved state.
pub fn config_values_as_edits(config: &BrushConfig) -> PresetEdits {
    PresetEdits {
        size: Some(config.diameter),
        opacity: Some(config.opacity),
        flow: Some(config.flow),
        spacing: Some(SpacingEdit { value: config.spacing, auto: config.auto_spacing }),
    }
}

/// Saves `edits` into preset `preset_id`: overwrites it, or saves a copy named `new_name` and returns its id.
pub fn save_edits(
    presets_dir: &Path,
    brushes_dir: &Path,
    preset_id: &str,
    edits: &PresetEdits,
    new_name: Option<&str>,
) -> Result<String, String> {
    let document = preset_store::load(presets_dir, preset_id).map_err(|error| error.to_string())?;
    let mut settings = document.settings().map_err(|error| error.to_string())?;
    let tip_width = predefined_tip_width(brushes_dir, settings.tip.as_ref().map(|tip| &tip.shape));
    apply_edits(&mut settings, edits, tip_width)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset_dto::{preset_dto, PresetDto};
    use crate::preset_store::test_support::TestDir;
    use sketch_core::brush::kpp::{CurveOption, KppDocument};
    use std::fs;

    const STUDIO_PEN: &[u8] = include_bytes!("../../resources/presets/studio_pen.kpp");

    fn auto_tip(diameter: f32, spacing: f32, auto_spacing: bool) -> Tip {
        Tip {
            shape: TipShape::Auto {
                diameter,
                ratio: 1.0,
                hfade: 0.5,
                vfade: 0.5,
                mask_id: "default".to_string(),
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
        }
    }

    fn predefined_tip(scale: f32) -> Tip {
        Tip {
            shape: TipShape::Predefined { brush_type: "img".to_string(), filename: "tip.gbr".to_string(), scale },
            ..auto_tip(1.0, 0.1, false)
        }
    }

    fn only(size: Option<f32>) -> PresetEdits {
        PresetEdits { size, ..PresetEdits::default() }
    }

    fn opacity_of(settings: &KppSettings) -> f32 {
        settings.option(OptionKind::Opacity).map(|option: &CurveOption| option.strength).unwrap()
    }

    #[test]
    fn size_sets_auto_tip_diameter() {
        let mut settings = settings_with(Some(auto_tip(12.0, 0.1, false)));
        apply_edits(&mut settings, &only(Some(30.0)), None).unwrap();
        assert!(matches!(settings.tip.unwrap().shape, TipShape::Auto { diameter, .. } if diameter == 30.0));
    }

    #[test]
    fn size_on_predefined_tip_is_scale_times_width() {
        let mut settings = settings_with(Some(predefined_tip(1.0)));
        apply_edits(&mut settings, &only(Some(16.0)), Some(32)).unwrap();
        assert!(matches!(settings.tip.unwrap().shape, TipShape::Predefined { scale, .. } if (scale - 0.5).abs() < 1e-6));
    }

    #[test]
    fn size_on_predefined_tip_needs_a_known_width() {
        let mut settings = settings_with(Some(predefined_tip(1.0)));
        assert!(apply_edits(&mut settings, &only(Some(16.0)), None).is_err());
        assert!(apply_edits(&mut settings, &only(Some(16.0)), Some(0)).is_err());
        assert!(matches!(settings.tip.unwrap().shape, TipShape::Predefined { scale, .. } if scale == 1.0));
    }

    #[test]
    fn size_and_spacing_without_a_tip_are_errors_but_opacity_is_fine() {
        let mut settings = settings_with(None);
        assert!(apply_edits(&mut settings, &only(Some(5.0)), None).is_err());
        let spacing = PresetEdits { spacing: Some(SpacingEdit { value: 0.2, auto: false }), ..PresetEdits::default() };
        assert!(apply_edits(&mut settings, &spacing, None).is_err());
        let opacity = PresetEdits { opacity: Some(0.3), ..PresetEdits::default() };
        apply_edits(&mut settings, &opacity, None).unwrap();
        assert_eq!(opacity_of(&settings), 0.3);
    }

    #[test]
    fn fixed_spacing_writes_spacing_and_keeps_auto_off() {
        let mut settings = settings_with(Some(auto_tip(12.0, 0.1, true)));
        let edits = PresetEdits { spacing: Some(SpacingEdit { value: 0.25, auto: false }), ..PresetEdits::default() };
        apply_edits(&mut settings, &edits, None).unwrap();
        let tip = settings.tip.unwrap();
        assert_eq!((tip.spacing, tip.auto_spacing), (0.25, false));
    }

    #[test]
    fn auto_spacing_writes_the_coefficient_and_sets_the_flag() {
        let mut settings = settings_with(Some(auto_tip(12.0, 0.1, false)));
        let edits = PresetEdits { spacing: Some(SpacingEdit { value: 2.0, auto: true }), ..PresetEdits::default() };
        apply_edits(&mut settings, &edits, None).unwrap();
        let tip = settings.tip.unwrap();
        assert_eq!((tip.spacing, tip.auto_spacing), (2.0, true));
    }

    #[test]
    fn opacity_and_flow_write_their_option_strengths() {
        let mut settings = settings_with(None);
        let edits = PresetEdits { opacity: Some(0.4), flow: Some(0.6), ..PresetEdits::default() };
        apply_edits(&mut settings, &edits, None).unwrap();
        assert_eq!(opacity_of(&settings), 0.4);
        assert_eq!(settings.option(OptionKind::Flow).unwrap().strength, 0.6);
    }

    #[test]
    fn empty_edits_change_nothing() {
        let mut settings = settings_with(Some(auto_tip(12.0, 0.1, false)));
        apply_edits(&mut settings, &PresetEdits::default(), None).unwrap();
        let tip = settings.tip.unwrap();
        assert!(matches!(tip.shape, TipShape::Auto { diameter, .. } if diameter == 12.0));
        assert_eq!((tip.spacing, tip.auto_spacing), (0.1, false));
    }

    #[test]
    fn engine_config_gets_only_the_edited_fields() {
        let mut config = BrushConfig::default();
        let before = config.clone();
        let edits = PresetEdits { size: Some(7.0), spacing: Some(SpacingEdit { value: 3.0, auto: true }), ..PresetEdits::default() };
        apply_edits_to_config(&mut config, &edits);
        assert_eq!((config.diameter, config.spacing, config.auto_spacing), (7.0, 3.0, true));
        assert_eq!((config.opacity, config.flow), (before.opacity, before.flow));
    }

    #[test]
    fn config_values_round_trip_as_edits() {
        let mut config = BrushConfig::default();
        config.opacity = 0.2;
        config.auto_spacing = true;
        let edits = config_values_as_edits(&config);
        assert_eq!(edits.opacity, Some(0.2));
        assert_eq!(edits.spacing, Some(SpacingEdit { value: config.spacing, auto: true }));
    }

    fn write_studio_pen(presets: &Path) {
        fs::write(presets.join("Pen.kpp"), STUDIO_PEN).unwrap();
    }

    fn dto_of(presets: &Path) -> PresetDto {
        let settings = KppDocument::parse(&fs::read(presets.join("Pen.kpp")).unwrap()).unwrap().settings().unwrap();
        preset_dto("Pen.kpp", &settings, Vec::new(), None)
    }

    #[test]
    fn save_then_reopen_keeps_the_change_and_leaves_other_params_untouched() {
        let presets = TestDir::new("studio_save_reopen");
        let brushes = TestDir::new("studio_save_reopen_brushes");
        write_studio_pen(presets.path());
        let before = dto_of(presets.path());
        let edits = PresetEdits { opacity: Some(0.25), ..PresetEdits::default() };

        assert_eq!(save_edits(presets.path(), brushes.path(), "Pen.kpp", &edits, None).unwrap(), "Pen.kpp");

        let after = dto_of(presets.path());
        assert_eq!(after.engine_parameters.base_opacity, 0.25);
        let mut expected = after;
        expected.engine_parameters.base_opacity = before.engine_parameters.base_opacity;
        assert_eq!(serde_json::to_value(&expected).unwrap(), serde_json::to_value(&before).unwrap());
    }

    #[test]
    fn save_as_new_copies_the_edit_and_keeps_the_source() {
        let presets = TestDir::new("studio_save_new");
        let brushes = TestDir::new("studio_save_new_brushes");
        write_studio_pen(presets.path());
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
        write_studio_pen(presets.path());
        let mut incoming = dto_of(presets.path());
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
}
