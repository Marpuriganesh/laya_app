//! Brush library preview rows: one saved preset painted by the real Rust engine, returned as raw RGBA8.
//!
//! The paint runs on a blocking thread and uses its own engine and canvas, so the live engine that
//! the user draws with is never touched.

use crate::{preset_commands, preset_store, resources};
use sketch_core::brush::{preset_files, preview};
use sketch_core::BrushConfig;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use tauri::ipc::Response;
use tauri::Manager;

/// Largest preview side in pixels. Bigger requests are refused.
const MAX_PREVIEW_SIDE: u32 = 1024;
/// Bump when the painted pixels change (for example an engine or preview fix), so old cache files are ignored.
const PREVIEW_CACHE_VERSION: u32 = 2;

/// Cache file for one preview, keyed by the preset's modification time (nanoseconds) and the size.
/// A changed `.kpp` gets a new name, so the old file is never served again.
pub fn cache_file_path(cache_dir: &Path, preset_id: &str, modified_nanos: u128, width: u32, height: u32) -> PathBuf {
    cache_dir
        .join(format!("v{PREVIEW_CACHE_VERSION}"))
        .join(format!("{preset_id}-{modified_nanos}-{width}x{height}.rgba"))
}

/// The cached pixels, or None when the file is missing or has the wrong size (then the caller paints again).
pub fn read_cached_preview(path: &Path, width: u32, height: u32) -> Option<Vec<u8>> {
    let pixels = std::fs::read(path).ok()?;
    (pixels.len() == width as usize * height as usize * 4).then_some(pixels)
}

/// Writes the pixels through a temporary file, so a reader never sees a half-written cache file.
/// Best effort: a failed write only means the next request paints again.
pub fn write_cached_preview(path: &Path, pixels: &[u8]) {
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let temporary = path.with_extension("tmp");
    if std::fs::write(&temporary, pixels).is_ok() {
        let _ = std::fs::rename(&temporary, path);
    }
}

/// The preset file's modification time in nanoseconds, or None when it cannot be read.
fn modified_nanos(path: &Path) -> Option<u128> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    modified.duration_since(UNIX_EPOCH).ok().map(|since| since.as_nanos())
}

/// Returns the cached preview of a preset, or paints it and stores it. Without a readable mtime, always paints.
pub fn cached_or_render(cache_dir: &Path, kpp_path: &Path, preset_id: &str, render: impl FnOnce() -> Result<Vec<u8>, String>, width: u32, height: u32) -> Result<Vec<u8>, String> {
    let Some(modified) = modified_nanos(kpp_path) else {
        return render();
    };
    let path = cache_file_path(cache_dir, preset_id, modified, width, height);
    if let Some(pixels) = read_cached_preview(&path, width, height) {
        return Ok(pixels);
    }
    let pixels = render()?;
    write_cached_preview(&path, &pixels);
    Ok(pixels)
}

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

/// Folder for cached previews under the app cache dir (falls back to the app data dir when it is unknown).
fn preview_cache_root(app: &tauri::AppHandle) -> PathBuf {
    app.path().app_cache_dir().unwrap_or_else(|_| resources::get_resources_root(app)).join("brush_previews")
}

/// `width * height * 4` RGBA8 bytes of preset `preset_id` on a transparent background, sent as a raw binary response.
#[tauri::command]
pub async fn rust_brush_preview(app: tauri::AppHandle, preset_id: String, width: u32, height: u32) -> Result<Response, String> {
    check_preview_request(&preset_id, width, height)?;
    let (presets_dir, brushes_dir) = preset_commands::preset_dirs(&app)?;
    let patterns_dir = resources::get_resources_root(&app).join("patterns");
    let cache_dir = preview_cache_root(&app);
    let pixels = tauri::async_runtime::spawn_blocking(move || {
        let kpp_path = presets_dir.join(&preset_id);
        cached_or_render(&cache_dir, &kpp_path, &preset_id, || render_preset_preview(&kpp_path, &brushes_dir, &patterns_dir, width, height), width, height)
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
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(relative)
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
        assert!(pixels.chunks_exact(4).any(|px| px[3] != 0));
    }

    #[test]
    fn cache_path_changes_with_mtime_size_and_version() {
        let dir = Path::new("/cache");
        let base = cache_file_path(dir, "Ink.kpp", 5, 352, 80);
        assert_ne!(base, cache_file_path(dir, "Ink.kpp", 6, 352, 80));
        assert_ne!(base, cache_file_path(dir, "Ink.kpp", 5, 176, 40));
        assert!(base.to_string_lossy().contains(&format!("v{PREVIEW_CACHE_VERSION}")));
    }

    #[test]
    fn cache_round_trip_rejects_wrong_sizes_and_missing_files() {
        let dir = std::env::temp_dir().join(format!("brush_preview_cache_{}", std::process::id()));
        let path = cache_file_path(&dir, "Ink.kpp", 1, 2, 1);
        assert!(read_cached_preview(&path, 2, 1).is_none(), "missing file");
        write_cached_preview(&path, &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(read_cached_preview(&path, 2, 1), Some(vec![1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(read_cached_preview(&path, 1, 1).is_none(), "wrong size is not served");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_or_render_paints_once_then_reads_the_cache() {
        let dir = std::env::temp_dir().join(format!("brush_preview_once_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let kpp = dir.join("Ink.kpp");
        std::fs::write(&kpp, b"x").unwrap();
        let mut paints = 0;
        let mut render = || {
            paints += 1;
            Ok(vec![9u8; 4])
        };
        let first = cached_or_render(&dir.join("cache"), &kpp, "Ink.kpp", &mut render, 1, 1).unwrap();
        let second = cached_or_render(&dir.join("cache"), &kpp, "Ink.kpp", &mut render, 1, 1).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(first, vec![9u8; 4]);
        assert_eq!(second, first);
        assert_eq!(paints, 1);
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
