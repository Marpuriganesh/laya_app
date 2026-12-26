//! Brush library preview rows: one saved preset painted by the real Rust engine, returned as raw RGBA8.
//!
//! The paint runs on a blocking thread and uses its own engine and canvas, so the live engine that
//! the user draws with is never touched.

use crate::{preset_commands, preset_store, resources};
use sketch_core::brush::{preset_files, preview};
use sketch_core::BrushConfig;
use std::path::Path;
use tauri::ipc::Response;

/// Largest preview side in pixels. Bigger requests are refused.
const MAX_PREVIEW_SIDE: u32 = 1024;

/// Checks the request before any file is read: a plain preset id and a size within the limit.
pub fn check_preview_request(preset_id: &str, width: u32, height: u32) -> Result<(), String> {
    preset_store::validate_id(preset_id).map_err(|error| error.to_string())?;
    let in_range = |side: u32| (1..=MAX_PREVIEW_SIDE).contains(&side);
    if !in_range(width) || !in_range(height) {
        return Err(format!("preview size {width}x{height} is outside 1..={MAX_PREVIEW_SIDE}"));
    }
    Ok(())
}

/// Loads the preset file and paints the standard preview with it. Errors for an unsupported engine,
/// so the library never asks for a preview of a brush it cannot paint.
pub fn render_preset_preview(
    kpp_path: &Path,
    brushes_dir: &Path,
    patterns_dir: &Path,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let base = BrushConfig::native_app_default();
    let loaded = preset_files::load_brush_from_files(kpp_path, brushes_dir, patterns_dir, &base).map_err(|error| error.to_string())?;
    if !loaded.engine_supported {
        return Err(format!("{} uses an engine that is not available yet", kpp_path.display()));
    }
    Ok(preview::render_preview(&loaded, width, height))
}

/// `width * height * 4` RGBA8 bytes of preset `preset_id` over white paper, sent as a raw binary response.
#[tauri::command]
pub async fn rust_brush_preview(app: tauri::AppHandle, preset_id: String, width: u32, height: u32) -> Result<Response, String> {
    check_preview_request(&preset_id, width, height)?;
    let (presets_dir, brushes_dir) = preset_commands::preset_dirs(&app)?;
    let patterns_dir = resources::get_resources_root(&app).join("patterns");
    let pixels = tauri::async_runtime::spawn_blocking(move || {
        render_preset_preview(&presets_dir.join(&preset_id), &brushes_dir, &patterns_dir, width, height)
    })
    .await
    .map_err(|error| error.to_string())??;
    Ok(Response::new(pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo_path(relative: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(relative)
    }

    #[test]
    fn request_checks_refuse_bad_ids_and_sizes_before_any_file_is_read() {
        assert!(check_preview_request("Ink.kpp", 320, 88).is_ok());
        assert!(check_preview_request("../Ink.kpp", 320, 88).is_err());
        assert!(check_preview_request("Ink.txt", 320, 88).is_err());
        assert!(check_preview_request("Ink.kpp", 0, 88).is_err());
        assert!(check_preview_request("Ink.kpp", 320, 0).is_err());
        assert!(check_preview_request("Ink.kpp", MAX_PREVIEW_SIDE + 1, 88).is_err());
        assert!(check_preview_request("Ink.kpp", 320, MAX_PREVIEW_SIDE).is_ok());
    }

    #[test]
    fn the_shipped_studio_pen_paints_real_ink() {
        let brushes = repo_path("resources/brushes");
        let patterns = repo_path("resources/patterns");
        let pixels = render_preset_preview(&repo_path("resources/presets/studio_pen.kpp"), &brushes, &patterns, 160, 44).unwrap();
        assert_eq!(pixels.len(), 160 * 44 * 4);
        assert!(pixels.chunks_exact(4).any(|px| px[0] != 255 || px[1] != 255 || px[2] != 255));
    }

    #[test]
    fn a_missing_preset_file_is_an_error() {
        let brushes = repo_path("resources/brushes");
        let patterns = repo_path("resources/patterns");
        let result = render_preset_preview(&repo_path("resources/presets/nope.kpp"), &brushes, &patterns, 40, 20);
        assert!(result.is_err());
    }

    #[test]
    fn a_corrupt_preset_file_is_an_error() {
        let dir = std::env::temp_dir().join(format!("brush_preview_corrupt_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Bad.kpp");
        std::fs::write(&path, b"junk").unwrap();
        let result = render_preset_preview(&path, &dir, &dir, 40, 20);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(result.is_err());
    }
}
