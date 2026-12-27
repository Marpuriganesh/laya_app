//! Tauri commands for the brush presets folder: list, save, delete, import.

use crate::preset_dto::{parse_tip_width, preset_dto, PresetDto, PresetListDto, PresetWarningDto};
use crate::preset_import::{self, ImportReport, ImportTargets};
use crate::studio_commands::finish_save;
use crate::studio_session::StudioState;
use crate::{brush_library, preset_apply, preset_store, resources};
use sketch_core::brush::kpp::TipShape;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::State;

/// The presets folder and the predefined tip (`brushes`) folder, created if missing.
pub(crate) fn preset_dirs(app: &tauri::AppHandle) -> Result<(PathBuf, PathBuf), String> {
    resources::ensure_resource_directories(app)?;
    let root = resources::get_resources_root(app);
    Ok((root.join("presets"), root.join("brushes")))
}

#[tauri::command]
pub async fn rust_preset_list(app: tauri::AppHandle) -> Result<PresetListDto, String> {
    let (presets_dir, brushes_dir) = preset_dirs(&app)?;
    let list = preset_store::list(&presets_dir).map_err(|e| e.to_string())?;

    let mut presets = Vec::new();
    let mut warnings: Vec<PresetWarningDto> = list
        .warnings
        .into_iter()
        .map(|warning| PresetWarningDto { id: warning.id, message: warning.message })
        .collect();
    for (id, document) in &list.presets {
        match document.settings() {
            Ok(settings) => {
                let thumbnail = fs::read(presets_dir.join(id)).unwrap_or_default();
                let tip_width = predefined_tip_width(&brushes_dir, settings.tip.as_ref().map(|tip| &tip.shape));
                presets.push(preset_dto(id, &settings, thumbnail, tip_width));
            }
            Err(error) => warnings.push(PresetWarningDto { id: id.clone(), message: error.to_string() }),
        }
    }
    Ok(PresetListDto { presets, warnings })
}

/// Writes the edited preset back to its own file. Unsaved Studio edits of the preset win for their fields.
#[tauri::command]
pub async fn rust_preset_overwrite(app: tauri::AppHandle, state: State<'_, StudioState>, preset: PresetDto) -> Result<(), String> {
    let (presets_dir, brushes_dir) = preset_dirs(&app)?;
    let edits = state.inner.lock().unwrap().edits_of(&preset.preset_id);
    preset_apply::overwrite_preset(&presets_dir, &brushes_dir, &preset, &edits)?;
    finish_save(&app, &state, &preset.preset_id)
}

/// Saves the edited preset as a new file. Returns the new preset id. Unsaved Studio edits of the source win for their fields.
#[tauri::command]
pub async fn rust_preset_save_new(app: tauri::AppHandle, state: State<'_, StudioState>, source_id: String, preset: PresetDto) -> Result<String, String> {
    let (presets_dir, brushes_dir) = preset_dirs(&app)?;
    let edits = state.inner.lock().unwrap().edits_of(&source_id);
    let new_id = preset_apply::save_new_preset(&presets_dir, &brushes_dir, &source_id, &preset, &edits)?;
    finish_save(&app, &state, &source_id)?;
    Ok(new_id)
}

/// Moves the preset file into `.deleted/`.
#[tauri::command]
pub async fn rust_preset_delete(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let (presets_dir, _) = preset_dirs(&app)?;
    preset_store::delete(&presets_dir, &id).map_err(|error| error.to_string())?;
    brush_library::forget_deleted_preset(&resources::get_resources_root(&app), &id);
    Ok(())
}

/// Imports a `.kpp` or `.bundle` file into the presets, brushes and patterns folders.
#[tauri::command]
pub async fn rust_preset_import(app: tauri::AppHandle, path: String) -> Result<ImportReport, String> {
    let (presets, brushes) = preset_dirs(&app)?;
    let patterns = resources::get_resources_root(&app).join("patterns");
    let targets = ImportTargets { presets: &presets, brushes: &brushes, patterns: &patterns };
    let report = preset_import::import_file(Path::new(&path), targets).map_err(|error| error.to_string())?;
    let source_name = Path::new(&path).file_name().and_then(|name| name.to_str()).unwrap_or_default();
    brush_library::record_import(&resources::get_resources_root(&app), source_name, &report);
    Ok(report)
}

/// Imports a `.kpp` or `.bundle` the webview read as bytes (picked files have no path there).
#[tauri::command]
pub async fn rust_preset_import_bytes(app: tauri::AppHandle, file_name: String, bytes: Vec<u8>) -> Result<ImportReport, String> {
    let (presets, brushes) = preset_dirs(&app)?;
    let patterns = resources::get_resources_root(&app).join("patterns");
    let targets = ImportTargets { presets: &presets, brushes: &brushes, patterns: &patterns };
    let report = preset_import::import_bytes(&file_name, &bytes, targets).map_err(|error| error.to_string())?;
    brush_library::record_import(&resources::get_resources_root(&app), &file_name, &report);
    Ok(report)
}

/// Width of the predefined tip image, or `None` for other tip shapes and unreadable files.
pub(crate) fn predefined_tip_width(brushes_dir: &Path, shape: Option<&TipShape>) -> Option<u32> {
    let Some(TipShape::Predefined { filename, .. }) = shape else {
        return None;
    };
    predefined_tip_width_of(brushes_dir, filename)
}

/// Width of the predefined tip image named `filename` in the brushes folder, or `None` when it is unreadable.
pub(crate) fn predefined_tip_width_of(brushes_dir: &Path, filename: &str) -> Option<u32> {
    // Keep the lookup inside the brushes folder: no separators, no parent references.
    if filename.is_empty() || filename.contains(['/', '\\', '\0']) {
        return None;
    }
    let bytes = fs::read(brushes_dir.join(filename)).ok()?;
    parse_tip_width(filename, &bytes)
}
