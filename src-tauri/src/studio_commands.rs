//! Read-only Brush Studio command: opens a preset and returns its full snapshot.
//! It never installs the brush into the engine and never changes global state.

use crate::studio_dto::{studio_snapshot, StudioSnapshotDto, StudioSource};
use crate::studio_images::{pattern_png_for_file, tip_png_for_file};
use crate::{preset_commands, preset_store, resources};
use sketch_core::brush::kpp::TipShape;
use sketch_core::brush::preset_files::{self, safe_asset_name};
use sketch_core::brush::BrushConfig;
use std::fs;
use std::path::Path;

/// Returns the snapshot of preset `preset_id`. The preset is read from disk and mapped; nothing is installed.
#[tauri::command]
pub async fn rust_studio_open(app: tauri::AppHandle, preset_id: String) -> Result<StudioSnapshotDto, String> {
    preset_store::validate_id(&preset_id).map_err(|error| error.to_string())?;
    let (presets_dir, brushes_dir) = preset_commands::preset_dirs(&app)?;
    let patterns_dir = resources::get_resources_root(&app).join("patterns");
    let document = preset_store::load(&presets_dir, &preset_id).map_err(|error| error.to_string())?;
    let settings = document.settings().map_err(|error| error.to_string())?;
    // `base` only supplies app-level fields; the loader's ignored list and engine support do not depend on it.
    let loaded = preset_files::load_brush_from_files(&presets_dir.join(&preset_id), &brushes_dir, &patterns_dir, &BrushConfig::default())
        .map_err(|error| error.to_string())?;
    let tip_shape = settings.tip.as_ref().map(|tip| &tip.shape);
    let tip_image_width = preset_commands::predefined_tip_width(&brushes_dir, tip_shape);
    let tip_file_missing = match tip_shape {
        Some(TipShape::Predefined { filename, .. }) => asset_missing(&brushes_dir, filename),
        _ => false,
    };
    let pattern_missing = settings.texture.as_ref().is_some_and(|texture| asset_missing(&patterns_dir, &texture.pattern_file));
    let source = StudioSource {
        preset_id: &preset_id,
        settings: &settings,
        loaded: &loaded,
        tip_image_width,
        tip_file_missing,
        pattern_missing,
    };
    Ok(studio_snapshot(&source))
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
