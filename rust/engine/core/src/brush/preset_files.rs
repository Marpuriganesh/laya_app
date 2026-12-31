//! Loads a `.kpp` file from disk into a `BrushConfig`, finding its tip and pattern files by name.
//!
//! This is the file-level wrapper around `preset_load::load_brush`. It has no Tauri types, so the
//! app and a future CLI can share it. Asset names come from inside the preset file, so they are
//! untrusted: only the last path component is used, and it is always looked up inside the given folder.

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use super::config::BrushConfig;
use super::kpp::{KppDocument, KppError, KppSettings, SpacingPair, TipShape};
use super::preset_load::{load_brush, AssetFile, BrushAssets, LoadedBrush};

/// Why a preset file could not be turned into a brush. A missing tip or pattern is not an error:
/// it is reported in `LoadedBrush::ignored`.
#[derive(Debug)]
pub enum PresetFileError {
    Io(io::Error),
    Kpp(KppError),
}

impl fmt::Display for PresetFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Kpp(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for PresetFileError {}

impl From<io::Error> for PresetFileError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<KppError> for PresetFileError {
    fn from(error: KppError) -> Self {
        Self::Kpp(error)
    }
}

/// File names of the image assets a preset refers to, as `load_brush_from_files` would look them up.
/// A recorder copies exactly these files next to the preset so the copy loads without the library.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PresetAssetNames {
    pub tip: Option<String>,
    pub pattern: Option<String>,
}

/// Reads the asset names from preset bytes. Names are reduced to their last path component.
pub fn preset_asset_names(kpp_bytes: &[u8]) -> Result<PresetAssetNames, PresetFileError> {
    let settings = KppDocument::parse(kpp_bytes)?.settings()?;
    let tip = match settings.tip.as_ref().map(|tip| &tip.shape) {
        Some(TipShape::Predefined { filename, .. }) => safe_asset_name(filename).map(str::to_string),
        _ => None,
    };
    let pattern = settings.texture.as_ref().and_then(|texture| safe_asset_name(&texture.pattern_file).map(str::to_string));
    Ok(PresetAssetNames { tip, pattern })
}

/// Reads the preset at `kpp_path`, finds its tip in `brushes_dir` and its pattern in `patterns_dir`
/// by file name, and maps it onto `base` with `load_brush`.
pub fn load_brush_from_files(
    kpp_path: &Path,
    brushes_dir: &Path,
    patterns_dir: &Path,
    base: &BrushConfig,
) -> Result<LoadedBrush, PresetFileError> {
    let bytes = fs::read(kpp_path)?;
    let document = KppDocument::parse(&bytes)?;
    let settings = document.settings()?;
    Ok(load_brush_from_settings(&settings, document.spacing_pair(), brushes_dir, patterns_dir, base))
}

/// The engine config of `settings`, with its tip and pattern read from the given folders. `spacing_pair` is
/// the pair the file keeps. The Studio uses this for edited settings, so a live edit and a reopen load the same way.
pub fn load_brush_from_settings(
    settings: &KppSettings,
    spacing_pair: SpacingPair,
    brushes_dir: &Path,
    patterns_dir: &Path,
    base: &BrushConfig,
) -> LoadedBrush {
    let assets = BrushAssets {
        tip: find_tip_asset(settings, brushes_dir),
        pattern: find_pattern_asset(settings, patterns_dir),
    };
    let mut loaded = load_brush(settings, base, &assets);
    loaded.spacing_pair = spacing_pair;
    loaded
}

fn find_tip_asset(settings: &KppSettings, brushes_dir: &Path) -> Option<AssetFile> {
    match settings.tip.as_ref().map(|tip| &tip.shape) {
        Some(TipShape::Predefined { filename, .. }) => read_asset(brushes_dir, filename),
        _ => None,
    }
}

fn find_pattern_asset(settings: &KppSettings, patterns_dir: &Path) -> Option<AssetFile> {
    let texture = settings.texture.as_ref()?;
    read_asset(patterns_dir, &texture.pattern_file)
}

/// Reads `dir/<basename of file_name>`. Returns `None` for unsafe names and unreadable files.
fn read_asset(dir: &Path, file_name: &str) -> Option<AssetFile> {
    let name = safe_asset_name(file_name)?;
    let bytes = fs::read(dir.join(name)).ok()?;
    Some((name.to_string(), bytes))
}

/// Last path component, accepting `/` and `\` separators. Empty, `.`, `..` and NUL names are refused,
/// so a name like `../secret.png` can only ever resolve to `secret.png` inside the folder.
pub fn safe_asset_name(file_name: &str) -> Option<&str> {
    let name = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let is_plain = !name.is_empty() && name != "." && name != ".." && !name.contains('\0');
    is_plain.then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::kpp::Tip;
    use crate::brush::tip::BrushTipType;
    use crate::brush::BrushConfig;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const STUDIO_PEN: &[u8] = include_bytes!("../../../../../resources/presets/studio_pen.kpp");

    /// A scratch folder under the system temp dir, removed on drop. Only folders created here are deleted.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let unique = format!("sketch_preset_files_{}_{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
            let path = std::env::temp_dir().join(unique);
            fs::create_dir_all(path.join("brushes")).unwrap();
            fs::create_dir_all(path.join("patterns")).unwrap();
            Self(path)
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Writes a copy of the bundled studio pen whose tip is the image `tip_file`.
    fn write_preset_with_image_tip(scratch: &Scratch, tip_file: &str) -> PathBuf {
        let mut document = KppDocument::parse(STUDIO_PEN).unwrap();
        let mut settings = document.settings().unwrap();
        settings.tip = Some(Tip {
            shape: TipShape::Predefined { brush_type: "img".into(), filename: tip_file.into(), scale: 1.0, image: Default::default() },
            spacing: 0.1,
            auto_spacing: false, angle: 0.0, density: 1.0, randomness: 0.0,
        });
        document.apply(&settings).unwrap();
        let path = scratch.path("preset.kpp");
        fs::write(&path, document.to_bytes()).unwrap();
        path
    }

    fn write_png(path: &Path, width: u32, height: u32) {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&vec![255u8; (width * height * 4) as usize]).unwrap();
        writer.finish().unwrap();
        fs::write(path, out).unwrap();
    }

    #[test]
    fn missing_preset_file_is_an_io_error() {
        let scratch = Scratch::new();
        let result = load_brush_from_files(&scratch.path("nope.kpp"), &scratch.path("brushes"), &scratch.path("patterns"), &BrushConfig::default());
        match result {
            Err(PresetFileError::Io(error)) => assert_eq!(error.kind(), io::ErrorKind::NotFound),
            other => panic!("expected io error, got {other:?}"),
        }
    }

    #[test]
    fn corrupt_preset_file_is_a_kpp_error() {
        let scratch = Scratch::new();
        let path = scratch.path("bad.kpp");
        fs::write(&path, [1u8, 2, 3, 4]).unwrap();
        let result = load_brush_from_files(&path, &scratch.path("brushes"), &scratch.path("patterns"), &BrushConfig::default());
        assert!(matches!(result, Err(PresetFileError::Kpp(_))), "{result:?}");
    }

    #[test]
    fn bundled_preset_loads_from_disk_without_assets() {
        let scratch = Scratch::new();
        let path = scratch.path("studio_pen.kpp");
        fs::write(&path, STUDIO_PEN).unwrap();
        let loaded = load_brush_from_files(&path, &scratch.path("brushes"), &scratch.path("patterns"), &BrushConfig::default()).unwrap();
        assert!(loaded.engine_supported);
        assert!((loaded.config.diameter - 24.0).abs() < 1e-4);
        assert!(loaded.ignored.is_empty(), "{:?}", loaded.ignored);
    }

    #[test]
    fn missing_tip_file_falls_back_to_round_with_reason() {
        let scratch = Scratch::new();
        let path = write_preset_with_image_tip(&scratch, "gone.png");
        let loaded = load_brush_from_files(&path, &scratch.path("brushes"), &scratch.path("patterns"), &BrushConfig::default()).unwrap();
        assert!(matches!(loaded.config.tip_type, BrushTipType::Auto { .. }));
        assert!(loaded.ignored.iter().any(|line| line.contains("gone.png") && line.contains("missing")), "{:?}", loaded.ignored);
    }

    #[test]
    fn tip_is_found_by_basename_in_brushes_dir() {
        let scratch = Scratch::new();
        let path = write_preset_with_image_tip(&scratch, "C:\\Krita\\shape.png");
        write_png(&scratch.path("brushes").join("shape.png"), 6, 6);
        let loaded = load_brush_from_files(&path, &scratch.path("brushes"), &scratch.path("patterns"), &BrushConfig::default()).unwrap();
        match loaded.config.tip_type {
            BrushTipType::Predefined { tip_data, .. } => assert_eq!((tip_data.width, tip_data.height), (6, 6)),
            other => panic!("expected image tip, got {other:?}"),
        }
        assert!((loaded.config.diameter - 6.0).abs() < 1e-4);
    }

    #[test]
    fn path_traversal_in_tip_name_does_not_read_outside_brushes_dir() {
        let scratch = Scratch::new();
        // The file sits next to the brushes folder, where `../secret.png` would point.
        write_png(&scratch.path("secret.png"), 6, 6);
        let path = write_preset_with_image_tip(&scratch, "../secret.png");
        let loaded = load_brush_from_files(&path, &scratch.path("brushes"), &scratch.path("patterns"), &BrushConfig::default()).unwrap();
        assert!(matches!(loaded.config.tip_type, BrushTipType::Auto { .. }), "tip must not come from outside");
        assert!(loaded.ignored.iter().any(|line| line.contains("missing")), "{:?}", loaded.ignored);
    }

    #[test]
    fn dot_and_empty_asset_names_are_refused() {
        assert_eq!(safe_asset_name(".."), None);
        assert_eq!(safe_asset_name("."), None);
        assert_eq!(safe_asset_name(""), None);
        assert_eq!(safe_asset_name("a/"), None);
        assert_eq!(safe_asset_name("..\\..\\x"), Some("x"));
        assert_eq!(safe_asset_name("dir/tip.gbr"), Some("tip.gbr"));
    }

    const SKETCH_2B_PENCIL: &[u8] = include_bytes!("../../fixtures/krita/sketch_v2_2b_pencil.kpp");
    const OIL_BRISTLE: &[u8] = include_bytes!("../../fixtures/krita/sketch_v2_oil_bristle.png");

    #[test]
    fn bundled_pencil_finds_its_tip_after_import_layout() {
        // Krita's SK2-02 names `oil_bristle.png`. Import stores bundle tips flat in the brushes folder.
        let scratch = Scratch::new();
        fs::write(scratch.path("pencil.kpp"), SKETCH_2B_PENCIL).unwrap();
        fs::write(scratch.path("brushes").join("oil_bristle.png"), OIL_BRISTLE).unwrap();
        let loaded = load_brush_from_files(&scratch.path("pencil.kpp"), &scratch.path("brushes"), &scratch.path("patterns"), &BrushConfig::default())
            .unwrap();
        assert!(matches!(loaded.config.tip_type, BrushTipType::Predefined { .. }), "tip fell back: {:?}", loaded.ignored);
        assert!(loaded.ignored.iter().all(|line| !line.contains("tip")), "{:?}", loaded.ignored);
    }

    #[test]
    fn asset_names_reject_garbage_and_read_the_bundled_preset() {
        assert!(preset_asset_names(b"not a preset").is_err());
        let names = preset_asset_names(STUDIO_PEN).unwrap();
        assert!(names.tip.as_deref().map_or(true, |name| !name.contains('/')));
    }
}
