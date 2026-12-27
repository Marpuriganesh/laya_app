//! The tip and pattern files the Brush Studio can pick from the app's brushes and patterns folders. Lists them with a
//! small thumbnail each. Picking a file is a `StudioChange`; adding or deleting files is not done here.

use crate::studio_images::{pattern_png_for_file, thumbnail_png, tip_png_for_file};
use crate::studio_session::{PATTERN_FILE_EXTENSIONS, TIP_FILE_EXTENSIONS};
use serde::Serialize;
use std::fs;
use std::path::Path;

/// Longest side of a thumbnail in the picker grid, in pixels.
const THUMBNAIL_SIDE: u32 = 96;

/// One file in a picker. `painted` is false when the engine does not paint the file (`.gih` tips).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StudioAssetDto {
    pub name: String,
    pub painted: bool,
    /// PNG thumbnail, or `null` when the file cannot be decoded.
    pub thumbnail: Option<Vec<u8>>,
}

/// The tip files of the brushes folder, sorted by name. Each has a thumbnail when it decodes.
pub fn list_tip_files(brushes_dir: &Path) -> Vec<StudioAssetDto> {
    list_assets(brushes_dir, TIP_FILE_EXTENSIONS, |name, bytes| tip_png_for_file(name, bytes), |extension| extension != "gih")
}

/// The pattern files of the patterns folder, sorted by name. Each has a thumbnail when it decodes.
pub fn list_pattern_files(patterns_dir: &Path) -> Vec<StudioAssetDto> {
    list_assets(patterns_dir, PATTERN_FILE_EXTENSIONS, |name, bytes| pattern_png_for_file(name, bytes), |_| true)
}

/// Every file in `dir` whose extension is in `extensions`, sorted by name. A folder that cannot be read lists nothing.
fn list_assets(
    dir: &Path,
    extensions: &[&str],
    preview: impl Fn(&str, &[u8]) -> Result<Vec<u8>, String>,
    painted_for: impl Fn(&str) -> bool,
) -> Vec<StudioAssetDto> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| extension_of(name).is_some_and(|extension| extensions.contains(&extension.as_str())))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let extension = extension_of(&name).unwrap_or_default();
            let thumbnail = fs::read(dir.join(&name))
                .ok()
                .and_then(|bytes| preview(&name, &bytes).ok())
                .and_then(|png| thumbnail_png(&png, THUMBNAIL_SIDE).ok());
            StudioAssetDto { painted: painted_for(&extension), name, thumbnail }
        })
        .collect()
}

/// The lowercase extension of a plain file name, or `None` when it has none.
fn extension_of(name: &str) -> Option<String> {
    name.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("studio_assets_{label}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A 2x1 RGBA PNG, written by the same encoder the app uses for tips.
    fn tiny_png() -> Vec<u8> {
        crate::studio_images::tip_png_for_file("tip.png", &tiny_png_source()).unwrap()
    }

    fn tiny_png_source() -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, 2, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&[10, 20, 30, 255, 40, 50, 60, 128]).unwrap();
        out
    }

    #[test]
    fn lists_only_supported_extensions_sorted_by_name() {
        let dir = temp_dir("filter");
        fs::write(dir.join("b.png"), tiny_png_source()).unwrap();
        fs::write(dir.join("a.PNG"), tiny_png_source()).unwrap();
        fs::write(dir.join("notes.txt"), b"x").unwrap();
        fs::write(dir.join("c.gih"), b"not decoded").unwrap();
        let names: Vec<String> = list_tip_files(&dir).into_iter().map(|asset| asset.name).collect();
        assert_eq!(names, vec!["a.PNG", "b.png", "c.gih"]);
    }

    #[test]
    fn gih_is_listed_as_not_painted_and_has_no_thumbnail() {
        let dir = temp_dir("gih");
        fs::write(dir.join("stamp.gih"), b"not decoded").unwrap();
        fs::write(dir.join("dot.png"), tiny_png_source()).unwrap();
        let assets = list_tip_files(&dir);
        let gih = assets.iter().find(|asset| asset.name == "stamp.gih").unwrap();
        assert!(!gih.painted && gih.thumbnail.is_none());
        let png = assets.iter().find(|asset| asset.name == "dot.png").unwrap();
        assert!(png.painted && png.thumbnail.is_some());
    }

    #[test]
    fn thumbnail_is_a_png_no_larger_than_the_side() {
        let thumbnail = thumbnail_png(&tiny_png(), 1).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(thumbnail)).read_info().unwrap();
        let info = reader.next_frame(&mut vec![0; reader.output_buffer_size().unwrap()]).unwrap();
        assert!(info.width <= 1 && info.height <= 1);
    }

    #[test]
    fn missing_folder_lists_nothing() {
        assert!(list_pattern_files(Path::new("/definitely/not/here/sketch")).is_empty());
    }

    #[test]
    fn non_png_pattern_gets_no_thumbnail_but_stays_listed() {
        let dir = temp_dir("pat");
        fs::write(dir.join("broken.pat"), b"garbage").unwrap();
        let assets = list_pattern_files(&dir);
        assert_eq!(assets.len(), 1);
        assert!(assets[0].thumbnail.is_none() && assets[0].painted);
    }
}
