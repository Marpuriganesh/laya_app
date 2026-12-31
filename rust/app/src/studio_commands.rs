//! Brush Studio commands. Opening is read-only. Set, revert and save keep unsaved edits in `StudioState`, re-apply
//! them to the live engine when the preset is loaded, and emit `brush-changed` with the snapshot.

use crate::brush_commands::{install_engine_config, live_config_of_loaded};
use crate::studio_dto::{studio_snapshot, StudioSnapshotDto, StudioSource};
use crate::studio_edit::{apply_edits, drop_unchanged, edited_load, save_edits};
use crate::studio_assets::{list_pattern_files, list_tip_files, StudioAssetDto};
use crate::studio_images::{auto_tip_png, pattern_png_for_file, tip_png_for_file};
use crate::studio_session::{sanitize_change, PresetEdits, StudioChange, StudioState};
use crate::{preset_commands, preset_store, resources};
use sketch_core::brush::kpp::{krita_pattern_md5, KppSettings, TipShape};
use sketch_core::brush::preset_files::safe_asset_name;
use sketch_core::brush::BrushConfig;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, State};

/// Event name the UI listens to. Its payload is a `StudioSnapshotDto`.
pub const BRUSH_CHANGED_EVENT: &str = "brush-changed";

/// Returns the snapshot of preset `preset_id` with the session's revision and unsaved edits.
#[tauri::command]
pub async fn rust_studio_open(app: AppHandle, state: State<'_, StudioState>, preset_id: String) -> Result<StudioSnapshotDto, String> {
    snapshot_with_session(&app, &state, &preset_id)
}

/// Sets one field of `preset_id` as unsaved. A value equal to the file's is not kept as an edit. Returns the new revision.
#[tauri::command]
pub async fn rust_studio_set(app: AppHandle, state: State<'_, StudioState>, preset_id: String, change: StudioChange) -> Result<u64, String> {
    preset_store::validate_id(&preset_id).map_err(|error| error.to_string())?;
    let change = sanitize_change(change)?;
    let (presets_dir, brushes_dir) = preset_commands::preset_dirs(&app)?;
    let patterns_dir = patterns_folder(&app);
    let asset_md5 = check_asset_on_disk(&change, &brushes_dir, &patterns_dir)?;
    let file = file_settings(&presets_dir, &preset_id)?;
    let tip_width = preset_commands::predefined_tip_width(&brushes_dir, file.tip.as_ref().map(|tip| &tip.shape));
    let (revision, edits) = {
        let mut session = state.inner.lock().unwrap();
        let mut edits = session.edits_of(&preset_id);
        edits.record(change);
        if asset_md5.is_some() {
            edits.texture.pattern_md5 = asset_md5;
        }
        let edits = drop_unchanged(edits, &file, tip_width);
        // Refuse here what a save could not write (for example a size on a predefined tip of unknown width).
        apply_edits(&mut file.clone(), &edits, &|name| preset_commands::predefined_tip_width_of(&brushes_dir, name))?;
        let revision = session.store(&preset_id, edits.clone());
        (revision, edits)
    };
    reinstall_if_loaded(&app, &preset_id, &edits)?;
    emit_brush_changed(&app, &state, &preset_id)?;
    Ok(revision)
}

/// Checks the file a tip or pattern change names is in its folder. A pattern's MD5 text is returned for the save.
/// The name was already checked to be one plain file name (`sanitize_change`), so the join stays in the folder.
fn check_asset_on_disk(change: &StudioChange, brushes_dir: &Path, patterns_dir: &Path) -> Result<Option<String>, String> {
    match change {
        StudioChange::TipFile { file_name } => {
            if brushes_dir.join(file_name).is_file() {
                Ok(None)
            } else {
                Err(format!("tip file {file_name} is not in the brushes folder"))
            }
        }
        StudioChange::TexturePattern { file_name } => {
            let bytes = fs::read(patterns_dir.join(file_name)).map_err(|_| format!("pattern {file_name} is not in the patterns folder"))?;
            Ok(Some(krita_pattern_md5(&bytes)))
        }
        _ => Ok(None),
    }
}

/// The app's patterns folder (`resources/patterns`).
fn patterns_folder(app: &AppHandle) -> PathBuf {
    resources::get_resources_root(app).join("patterns")
}

/// The tip files of the brushes folder, for the Brush Tip picker. Each has a thumbnail when it decodes.
#[tauri::command]
pub async fn rust_studio_tip_files(app: AppHandle) -> Result<Vec<StudioAssetDto>, String> {
    let (_, brushes_dir) = preset_commands::preset_dirs(&app)?;
    Ok(list_tip_files(&brushes_dir))
}

/// The pattern files of the patterns folder, for the Texture picker. Each has a thumbnail when it decodes.
#[tauri::command]
pub async fn rust_studio_pattern_files(app: AppHandle) -> Result<Vec<StudioAssetDto>, String> {
    Ok(list_pattern_files(&patterns_folder(&app)))
}

/// Drops the unsaved edits of `preset_id` and puts the engine back to the file's values. Returns the new revision.
#[tauri::command]
pub async fn rust_studio_revert(app: AppHandle, state: State<'_, StudioState>, preset_id: String) -> Result<u64, String> {
    preset_store::validate_id(&preset_id).map_err(|error| error.to_string())?;
    let revision = state.inner.lock().unwrap().clear(&preset_id);
    reinstall_if_loaded(&app, &preset_id, &PresetEdits::default())?;
    emit_brush_changed(&app, &state, &preset_id)?;
    Ok(revision)
}

/// Writes the unsaved edits to the file: overwrites `preset_id`, or saves a copy named `new_name`.
/// Clears the edits of `preset_id` and returns the id written.
#[tauri::command]
pub async fn rust_studio_save(app: AppHandle, state: State<'_, StudioState>, preset_id: String, new_name: Option<String>) -> Result<String, String> {
    preset_store::validate_id(&preset_id).map_err(|error| error.to_string())?;
    let edits = state.inner.lock().unwrap().edits_of(&preset_id);
    let (presets_dir, brushes_dir) = preset_commands::preset_dirs(&app)?;
    let saved_id = save_edits(&presets_dir, &brushes_dir, &preset_id, &edits, new_name.as_deref())?;
    finish_save(&app, &state, &preset_id)?;
    Ok(saved_id)
}

/// Clears the unsaved edits of `preset_id` after a save and tells every window. Used by the older save commands too.
pub(crate) fn finish_save(app: &AppHandle, state: &StudioState, preset_id: &str) -> Result<(), String> {
    state.inner.lock().unwrap().clear(preset_id);
    emit_brush_changed(app, state, preset_id)
}

/// Sends the full snapshot of `preset_id` to every window.
fn emit_brush_changed(app: &AppHandle, state: &StudioState, preset_id: &str) -> Result<(), String> {
    let snapshot = snapshot_with_session(app, state, preset_id)?;
    app.emit(BRUSH_CHANGED_EVENT, snapshot).map_err(|error| error.to_string())
}

/// The merged snapshot plus the session's revision and unsaved edits of the preset.
fn snapshot_with_session(app: &AppHandle, state: &StudioState, preset_id: &str) -> Result<StudioSnapshotDto, String> {
    let (revision, edits) = {
        let session = state.inner.lock().unwrap();
        (session.revision(), session.edits_of(preset_id))
    };
    Ok(build_snapshot(app, preset_id, &edits)?.with_session(revision, edits))
}

/// The snapshot of preset `preset_id` with `edits` applied to the file. Reads files only; the engine is not touched.
fn build_snapshot(app: &AppHandle, preset_id: &str, edits: &PresetEdits) -> Result<StudioSnapshotDto, String> {
    let (presets_dir, brushes_dir) = preset_commands::preset_dirs(app)?;
    let patterns_dir = patterns_folder(app);
    snapshot_from_dirs(&presets_dir, &brushes_dir, &patterns_dir, preset_id, edits)
}

/// The snapshot of `preset_id` read from the given folders. Split from `build_snapshot` so tests can run without an app.
fn snapshot_from_dirs(
    presets_dir: &Path,
    brushes_dir: &Path,
    patterns_dir: &Path,
    preset_id: &str,
    edits: &PresetEdits,
) -> Result<StudioSnapshotDto, String> {
    preset_store::validate_id(preset_id).map_err(|error| error.to_string())?;
    // `base` only supplies app-level fields; the loader's ignored list and engine support do not depend on it.
    let (settings, loaded) = edited_load(presets_dir, brushes_dir, patterns_dir, preset_id, edits, &BrushConfig::default())?;
    let tip_shape = settings.tip.as_ref().map(|tip| &tip.shape);
    let tip_image_width = preset_commands::predefined_tip_width(brushes_dir, tip_shape);
    let tip_file_missing = match tip_shape {
        Some(TipShape::Predefined { filename, .. }) => asset_missing(brushes_dir, filename),
        _ => false,
    };
    let pattern_missing = settings.texture.as_ref().is_some_and(|texture| asset_missing(patterns_dir, &texture.pattern_file));
    let source = StudioSource {
        preset_id,
        settings: &settings,
        loaded: &loaded,
        tip_image_width,
        tip_file_missing,
        pattern_missing,
    };
    Ok(studio_snapshot(&source))
}

/// Puts the live engine in step with `edits` when `preset_id` is the loaded preset. The config is built by the same
/// load a reopen uses. The pressure curve stays, because the file does not hold it. Other presets are not touched.
fn reinstall_if_loaded(app: &AppHandle, preset_id: &str, edits: &PresetEdits) -> Result<(), String> {
    let Some(live) = live_config_of_loaded(preset_id) else {
        return Ok(());
    };
    let (presets_dir, brushes_dir) = preset_commands::preset_dirs(app)?;
    let patterns_dir = patterns_folder(app);
    let (_, loaded) = edited_load(&presets_dir, &brushes_dir, &patterns_dir, preset_id, edits, &live)?;
    if loaded.engine_supported {
        let config = BrushConfig { pressure_lut: live.pressure_lut.clone(), ..loaded.config };
        install_engine_config(config, preset_id)?;
    }
    Ok(())
}

/// The settings stored in the file of `preset_id`. Fails for a preset that is not in the presets folder.
fn file_settings(presets_dir: &Path, preset_id: &str) -> Result<KppSettings, String> {
    preset_store::load(presets_dir, preset_id).map_err(|error| error.to_string())?.settings().map_err(|error| error.to_string())
}

/// PNG bytes of the tip of `preset_id`: the generated shape of an auto tip, or the image of a predefined tip. `null`
/// when the preset has no tip, the image file is missing, or it cannot be decoded. Read-only: nothing is installed.
#[tauri::command]
pub async fn rust_studio_tip_image(app: tauri::AppHandle, preset_id: String) -> Result<Option<Vec<u8>>, String> {
    preset_store::validate_id(&preset_id).map_err(|error| error.to_string())?;
    let (presets_dir, brushes_dir) = preset_commands::preset_dirs(&app)?;
    let settings = preset_store::load(&presets_dir, &preset_id).map_err(|error| error.to_string())?.settings().map_err(|error| error.to_string())?;
    let Some(tip) = settings.tip.as_ref() else {
        return Ok(None);
    };
    match &tip.shape {
        TipShape::Auto { .. } => auto_tip_png(tip).map(Some),
        TipShape::Predefined { filename, .. } => {
            Ok(read_asset(&brushes_dir, filename).and_then(|(name, bytes)| tip_png_for_file(&name, &bytes).ok()))
        }
    }
}

/// PNG bytes of the texture pattern image of `preset_id`. `null` when the preset has no texture, the file is
/// missing, or it cannot be decoded. Read-only: nothing is installed in the engine.
#[tauri::command]
pub async fn rust_studio_pattern_image(app: tauri::AppHandle, preset_id: String) -> Result<Option<Vec<u8>>, String> {
    preset_store::validate_id(&preset_id).map_err(|error| error.to_string())?;
    let (presets_dir, _) = preset_commands::preset_dirs(&app)?;
    let patterns_dir = patterns_folder(&app);
    let settings = preset_store::load(&presets_dir, &preset_id).map_err(|error| error.to_string())?.settings().map_err(|error| error.to_string())?;
    let Some(texture) = settings.texture.as_ref() else {
        return Ok(None);
    };
    Ok(read_asset(&patterns_dir, &texture.pattern_file).and_then(|(name, bytes)| pattern_png_for_file(&name, &bytes).ok()))
}

/// Reads `dir/<basename>` for a preset asset name. `None` for unsafe names, missing or unreadable files.
/// Returns the safe base name too, because the decoder picks the format from its extension.
fn read_asset(dir: &Path, file_name: &str) -> Option<(String, Vec<u8>)> {
    let name = safe_asset_name(file_name)?;
    let bytes = fs::read(dir.join(name)).ok()?;
    Some((name.to_string(), bytes))
}

/// True when the asset named by the preset is not a file in `dir`. An unsafe name counts as missing.
fn asset_missing(dir: &Path, file_name: &str) -> bool {
    safe_asset_name(file_name).is_none_or(|name| !dir.join(name).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("studio_commands_{label}_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn invalid_preset_ids_are_rejected_before_any_read() {
        for id in ["../Ink.kpp", ".hidden.kpp", "Ink", "Ink.png", "sub/Ink.kpp", ".kpp"] {
            assert!(preset_store::validate_id(id).is_err(), "{id} should be rejected");
        }
        assert!(preset_store::validate_id("Ink.kpp").is_ok());
    }

    /// Snapshot of the SK2-10 bundle preset, read from `test-brushes`. `None` when the folder is not on this machine.
    fn sk2_10_snapshot(patterns: &Path) -> Option<StudioSnapshotDto> {
        let dir = crate::studio_edit::test_support::sketch_v2_dir()?;
        let presets = dir.join("paintoppresets");
        Some(snapshot_from_dirs(&presets, &dir.join("brushes"), patterns, "c) SK2-10 Squared Eraser.kpp", &PresetEdits::default()).unwrap())
    }

    #[test]
    fn sk2_10_snapshot_has_the_file_texture_and_its_pattern_resolves() {
        let Some(dir) = crate::studio_edit::test_support::sketch_v2_dir() else {
            eprintln!("skipped: test-brushes Sketch_V2 bundle is not on this machine");
            return;
        };
        let patterns = dir.join("patterns");
        let snapshot = sk2_10_snapshot(&patterns).unwrap();
        let texture = snapshot.texture.as_ref().expect("SK2-10 stores a texture");
        assert_eq!(texture.pattern_file, "Graphite_RealGrain_01.png");
        assert!(texture.enabled && texture.invert && texture.random_offset_x && texture.random_offset_y);
        assert_eq!((texture.mode, texture.offset_x, texture.offset_y, texture.cutoff_policy), (1, 95, 30, 0));
        assert_eq!((texture.brightness, texture.contrast, texture.neutral_point), (-0.25, 1.04, 0.7));
        assert_eq!((texture.scale, texture.cutoff_left, texture.cutoff_right), (1.0, 0.0, 255.0));
        assert!(!texture.pattern_missing);
        assert!(!snapshot.warnings.iter().any(|warning| warning.contains("pattern")));
        let strength = snapshot.options.iter().find(|option| option.kind == "Texture/Strength").unwrap();
        assert_eq!((strength.present, strength.use_curve, strength.curve_mode, strength.strength), (true, true, 4, 1.0));
        let (name, bytes) = read_asset(&patterns, &texture.pattern_file).expect("pattern file is in the patterns folder");
        let png = pattern_png_for_file(&name, &bytes).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn texture_values_still_show_when_the_pattern_file_is_missing() {
        if crate::studio_edit::test_support::sketch_v2_dir().is_none() {
            eprintln!("skipped: test-brushes Sketch_V2 bundle is not on this machine");
            return;
        }
        let empty = temp_dir("no_patterns");
        let snapshot = sk2_10_snapshot(&empty).unwrap();
        let texture = snapshot.texture.as_ref().unwrap();
        assert!(texture.pattern_missing);
        assert_eq!((texture.mode, texture.offset_x, texture.brightness), (1, 95, -0.25));
        assert!(snapshot.warnings.contains(&"pattern file Graphite_RealGrain_01.png is missing".to_string()));
        assert!(read_asset(&empty, &texture.pattern_file).is_none(), "no pattern image is returned for a missing file");
        fs::remove_dir_all(empty).unwrap();
    }

    #[test]
    fn asset_present_in_folder_is_not_missing() {
        let dir = temp_dir("present");
        fs::write(dir.join("tip.gbr"), b"x").unwrap();
        assert!(!asset_missing(&dir, "tip.gbr"));
        assert!(!asset_missing(&dir, "some\\folder\\tip.gbr"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn absent_or_unsafe_asset_counts_as_missing() {
        let dir = temp_dir("absent");
        assert!(asset_missing(&dir, "nope.gbr"));
        assert!(asset_missing(&dir, ".."));
        assert!(asset_missing(&dir, ""));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sk2_10_tip_values_appear_in_the_snapshot() {
        let Some(dir) = crate::studio_edit::test_support::sketch_v2_dir() else {
            eprintln!("skipped: test-brushes Sketch_V2 bundle is not on this machine");
            return;
        };
        let snapshot = sk2_10_snapshot(&dir.join("patterns")).unwrap();
        let tip = snapshot.tip.clone().expect("SK2-10 has a tip");
        let crate::studio_dto::TipShapeDto::Auto { diameter, ratio, hfade, vfade, mask_id, shape_type, antialias, spikes, painted, .. } = tip.shape.clone() else {
            panic!("SK2-10 has an auto tip: {:?}", tip);
        };
        assert_eq!((diameter, ratio, hfade, vfade), (80.0, 1.0, 0.49, 0.49));
        assert_eq!((mask_id.as_str(), shape_type.as_str(), antialias, spikes), ("default", "rect", true, 2.0));
        assert_eq!(tip.size, Some(80.0));
        assert!(painted.masks.contains(&"default") && !painted.shapes.contains(&shape_type.as_str()), "the engine draws a circle, so a rect is not painted");
        assert_eq!((tip.angle_radians, snapshot.spacing.auto, snapshot.spacing.fixed), (0.0, false, 0.1));
    }
}
