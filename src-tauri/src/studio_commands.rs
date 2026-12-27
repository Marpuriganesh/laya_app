//! Brush Studio commands. Opening is read-only. Set, revert and save keep unsaved edits in `StudioState`,
//! update the live engine config when the preset is loaded, and emit `brush-changed` with the snapshot.

use crate::brush_commands::apply_edits_if_loaded;
use crate::studio_dto::{studio_snapshot, StudioSnapshotDto, StudioSource};
use crate::studio_edit::{config_values_as_edits, save_edits};
use crate::studio_images::{pattern_png_for_file, tip_png_for_file};
use crate::studio_session::{sanitize_change, PresetEdits, StudioChange, StudioState};
use crate::{preset_commands, preset_store, resources};
use sketch_core::brush::kpp::TipShape;
use sketch_core::brush::preset_files::{self, safe_asset_name};
use sketch_core::brush::BrushConfig;
use std::fs;
use std::path::Path;
use tauri::{AppHandle, Emitter, State};

/// Event name the UI listens to. Its payload is a `StudioSnapshotDto`.
pub const BRUSH_CHANGED_EVENT: &str = "brush-changed";

/// Returns the snapshot of preset `preset_id` with the session's revision and unsaved edits.
#[tauri::command]
pub async fn rust_studio_open(app: AppHandle, state: State<'_, StudioState>, preset_id: String) -> Result<StudioSnapshotDto, String> {
    snapshot_with_session(&app, &state, &preset_id)
}

/// Sets one quick setting of `preset_id` as unsaved. Returns the new revision.
#[tauri::command]
pub async fn rust_studio_set(app: AppHandle, state: State<'_, StudioState>, preset_id: String, change: StudioChange) -> Result<u64, String> {
    preset_store::validate_id(&preset_id).map_err(|error| error.to_string())?;
    ensure_preset_exists(&app, &preset_id)?;
    let change = sanitize_change(change)?;
    let (revision, edits) = {
        let mut session = state.inner.lock().unwrap();
        let revision = session.record(&preset_id, change);
        (revision, session.edits_of(&preset_id))
    };
    apply_edits_if_loaded(&preset_id, &edits);
    emit_brush_changed(&app, &state, &preset_id)?;
    Ok(revision)
}

/// Drops the unsaved edits of `preset_id` and puts the engine back to the file's values. Returns the new revision.
#[tauri::command]
pub async fn rust_studio_revert(app: AppHandle, state: State<'_, StudioState>, preset_id: String) -> Result<u64, String> {
    preset_store::validate_id(&preset_id).map_err(|error| error.to_string())?;
    let saved = saved_values(&app, &preset_id)?;
    let revision = state.inner.lock().unwrap().clear(&preset_id);
    apply_edits_if_loaded(&preset_id, &saved);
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

/// The file snapshot plus the session's revision and unsaved edits of the preset.
fn snapshot_with_session(app: &AppHandle, state: &StudioState, preset_id: &str) -> Result<StudioSnapshotDto, String> {
    let snapshot = build_snapshot(app, preset_id)?;
    let session = state.inner.lock().unwrap();
    Ok(snapshot.with_session(session.revision(), session.edits_of(preset_id)))
}

/// The snapshot of preset `preset_id`, read from disk. Nothing is installed in the engine.
fn build_snapshot(app: &AppHandle, preset_id: &str) -> Result<StudioSnapshotDto, String> {
    preset_store::validate_id(preset_id).map_err(|error| error.to_string())?;
    let (presets_dir, brushes_dir) = preset_commands::preset_dirs(app)?;
    let patterns_dir = resources::get_resources_root(app).join("patterns");
    let document = preset_store::load(&presets_dir, preset_id).map_err(|error| error.to_string())?;
    let settings = document.settings().map_err(|error| error.to_string())?;
    // `base` only supplies app-level fields; the loader's ignored list and engine support do not depend on it.
    let loaded = preset_files::load_brush_from_files(&presets_dir.join(preset_id), &brushes_dir, &patterns_dir, &BrushConfig::default())
        .map_err(|error| error.to_string())?;
    let tip_shape = settings.tip.as_ref().map(|tip| &tip.shape);
    let tip_image_width = preset_commands::predefined_tip_width(&brushes_dir, tip_shape);
    let tip_file_missing = match tip_shape {
        Some(TipShape::Predefined { filename, .. }) => asset_missing(&brushes_dir, filename),
        _ => false,
    };
    let pattern_missing = settings.texture.as_ref().is_some_and(|texture| asset_missing(&patterns_dir, &texture.pattern_file));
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

/// The file's four quick values as edits. Putting the engine back to them is how a revert takes effect.
fn saved_values(app: &AppHandle, preset_id: &str) -> Result<PresetEdits, String> {
    let (presets_dir, brushes_dir) = preset_commands::preset_dirs(app)?;
    let patterns_dir = resources::get_resources_root(app).join("patterns");
    let loaded = preset_files::load_brush_from_files(&presets_dir.join(preset_id), &brushes_dir, &patterns_dir, &BrushConfig::default())
        .map_err(|error| error.to_string())?;
    Ok(config_values_as_edits(&loaded.config))
}

/// Fails for a preset that is not in the presets folder (unknown id or deleted file).
fn ensure_preset_exists(app: &AppHandle, preset_id: &str) -> Result<(), String> {
    let (presets_dir, _) = preset_commands::preset_dirs(app)?;
    preset_store::load(&presets_dir, preset_id).map(|_| ()).map_err(|error| error.to_string())
}

/// PNG bytes of the predefined tip image of `preset_id`. `null` when the preset has no image tip, the file is
/// missing, or it cannot be decoded. Read-only: nothing is installed in the engine.
#[tauri::command]
pub async fn rust_studio_tip_image(app: tauri::AppHandle, preset_id: String) -> Result<Option<Vec<u8>>, String> {
    preset_store::validate_id(&preset_id).map_err(|error| error.to_string())?;
    let (presets_dir, brushes_dir) = preset_commands::preset_dirs(&app)?;
    let settings = preset_store::load(&presets_dir, &preset_id).map_err(|error| error.to_string())?.settings().map_err(|error| error.to_string())?;
    let Some(TipShape::Predefined { filename, .. }) = settings.tip.as_ref().map(|tip| &tip.shape) else {
        return Ok(None);
    };
    Ok(read_asset(&brushes_dir, filename).and_then(|(name, bytes)| tip_png_for_file(&name, &bytes).ok()))
}

/// PNG bytes of the texture pattern image of `preset_id`. `null` when the preset has no texture, the file is
/// missing, or it cannot be decoded. Read-only: nothing is installed in the engine.
#[tauri::command]
pub async fn rust_studio_pattern_image(app: tauri::AppHandle, preset_id: String) -> Result<Option<Vec<u8>>, String> {
    preset_store::validate_id(&preset_id).map_err(|error| error.to_string())?;
    let (presets_dir, _) = preset_commands::preset_dirs(&app)?;
    let patterns_dir = resources::get_resources_root(&app).join("patterns");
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
}
