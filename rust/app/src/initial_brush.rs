//! The brush the native engine starts with, before the UI loads a library brush.
//! `studio_pen.kpp` is embedded in the binary, so it is always there at launch; it is read straight
//! from the bytes, with no resource folder involved. If it cannot be read, the engine falls back to
//! `BrushConfig::native_app_default`, so the app always has a brush.

use sketch_core::brush::kpp::KppDocument;
use sketch_core::brush::preset_files::load_brush_from_settings;
use sketch_core::BrushConfig;
use std::path::Path;

/// Read at compile time, so the launch brush is the committed file itself.
pub(crate) const STUDIO_PEN: &[u8] = include_bytes!("../../../resources/presets/studio_pen.kpp");

/// Turns `.kpp` bytes into an engine config on top of `base`. Errors when the bytes are not a
/// readable brush or use an engine this app cannot paint with.
///
/// The launch brush has an auto tip and no texture, so no tip or pattern folder is read; the
/// empty paths are never opened for it. A test asserts that.
pub fn brush_config_from_kpp(bytes: &[u8], base: &BrushConfig) -> Result<BrushConfig, String> {
    let document = KppDocument::parse(bytes).map_err(|error| error.to_string())?;
    let settings = document.settings().map_err(|error| error.to_string())?;
    let loaded = load_brush_from_settings(&settings, document.spacing_pair(), Path::new(""), Path::new(""), base);
    if !loaded.engine_supported {
        return Err(format!("brush '{}' uses an engine this app cannot paint with", settings.name));
    }
    Ok(loaded.config)
}

/// Reads a `.kpp` file and turns it into an engine config. A missing or unreadable file is an error.
pub fn brush_config_from_kpp_file(path: &Path, base: &BrushConfig) -> Result<BrushConfig, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("could not read {}: {error}", path.display()))?;
    brush_config_from_kpp(&bytes, base)
}

/// The config to use when the launch brush could not be loaded: `base`, with a logged warning.
pub fn or_fallback(loaded: Result<BrushConfig, String>, base: BrushConfig) -> BrushConfig {
    loaded.unwrap_or_else(|reason| {
        log::warn!("launch brush not loaded, using the default brush: {reason}");
        base
    })
}

/// The brush a fresh native engine starts with: the embedded `studio_pen.kpp`, or the default brush.
pub fn startup_brush_config() -> BrushConfig {
    let base = BrushConfig::native_app_default();
    or_fallback(brush_config_from_kpp(STUDIO_PEN, &base), base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sketch_core::brush::kpp::TipShape;

    fn base() -> BrushConfig {
        BrushConfig::native_app_default()
    }

    #[test]
    fn embedded_studio_pen_becomes_the_launch_brush() {
        let config = brush_config_from_kpp(STUDIO_PEN, &base()).expect("bundled brush loads");
        // Studio Pen is an auto tip of diameter 24, not the 32 px default.
        assert!((config.diameter - 24.0).abs() < 1e-4, "diameter {}", config.diameter);
        assert_ne!(config.diameter, base().diameter);
        assert!(!config.is_erase);
    }

    #[test]
    fn launch_brush_needs_no_asset_folders() {
        // The empty asset paths above are only safe while the file has an auto tip and no texture.
        let settings = KppDocument::parse(STUDIO_PEN).unwrap().settings().unwrap();
        assert!(matches!(settings.tip.as_ref().map(|tip| &tip.shape), Some(TipShape::Auto { .. })));
        assert!(settings.texture.is_none());
    }

    #[test]
    fn startup_brush_is_studio_pen_not_the_default() {
        assert!((startup_brush_config().diameter - 24.0).abs() < 1e-4);
    }

    #[test]
    fn corrupt_bytes_are_an_error() {
        assert!(brush_config_from_kpp(b"not a brush at all", &base()).is_err());
    }

    #[test]
    fn truncated_bytes_are_an_error() {
        assert!(brush_config_from_kpp(&STUDIO_PEN[..STUDIO_PEN.len() / 3], &base()).is_err());
    }

    #[test]
    fn empty_bytes_are_an_error() {
        assert!(brush_config_from_kpp(&[], &base()).is_err());
    }

    #[test]
    fn missing_file_is_an_error() {
        let path = std::env::temp_dir().join("sketch_initial_brush_missing_does_not_exist.kpp");
        let _ = std::fs::remove_file(&path);
        let error = brush_config_from_kpp_file(&path, &base()).expect_err("missing file fails");
        assert!(error.contains("could not read"), "{error}");
    }

    #[test]
    fn corrupt_file_is_an_error() {
        let path = std::env::temp_dir().join("sketch_initial_brush_corrupt.kpp");
        std::fs::write(&path, b"garbage").unwrap();
        let result = brush_config_from_kpp_file(&path, &base());
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
    }

    #[test]
    fn failed_load_falls_back_to_the_default_brush() {
        let fallback = or_fallback(Err("missing".into()), base());
        assert_eq!(fallback.diameter, base().diameter);
    }

    #[test]
    fn successful_load_is_kept_over_the_default() {
        let config = base();
        let mut loaded = base();
        loaded.diameter = 7.0;
        assert_eq!(or_fallback(Ok(loaded), config).diameter, 7.0);
    }
}
