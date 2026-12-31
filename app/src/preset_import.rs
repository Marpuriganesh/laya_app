//! Imports Krita brush presets from a single `.kpp` file or a `.bundle` zip into the app folders.
//!
//! A bundle holds `paintoppresets/`, `brushes/` and `patterns/` folders. Only the bare file
//! name of each entry is used, so nothing can be written outside the target folders, and
//! hidden names are ignored. A file is stored under its own name when that name is free or
//! already holds the same bytes (then it is skipped). Otherwise it gets a numeric suffix.
//! Existing files are never overwritten. Presets are not rewritten, so a tip or pattern
//! stored under a new name gets a warning.

use crate::preset_store::{numbered_name, validate_id};
use sketch_core::brush::kpp::KppDocument;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

/// Largest file read from a bundle entry or a single `.kpp`. Larger files are skipped with a warning.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

const PRESET_FOLDER: &str = "paintoppresets";
const BRUSH_FOLDER: &str = "brushes";
const PATTERN_FOLDER: &str = "patterns";
const PRESET_EXTENSION: &str = ".kpp";
const BUNDLE_EXTENSION: &str = ".bundle";
const TEMP_NAME_PREFIX: &str = ".import-";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ResourceKind {
    Preset,
    Brush,
    Pattern,
}

/// A file that was added or skipped, by the name it has in its folder.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedFile {
    pub kind: ResourceKind,
    pub file_name: String,
}

/// A file that was not imported as-is. `source` is the entry name or the source file name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportWarning {
    pub source: String,
    pub message: String,
}

#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub added: Vec<ImportedFile>,
    pub skipped: Vec<ImportedFile>,
    pub warnings: Vec<ImportWarning>,
}

/// Destination folders. Each one must already exist.
#[derive(Debug, Clone, Copy)]
pub struct ImportTargets<'a> {
    pub presets: &'a Path,
    pub brushes: &'a Path,
    pub patterns: &'a Path,
}

#[derive(Debug)]
pub enum ImportError {
    Io(io::Error),
    Zip(zip::result::ZipError),
    UnsupportedFile(String),
}

impl fmt::Display for ImportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Zip(error) => write!(formatter, "not a readable bundle: {error}"),
            Self::UnsupportedFile(name) => write!(formatter, "{name:?} is not a .kpp or .bundle file"),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<io::Error> for ImportError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<zip::result::ZipError> for ImportError {
    fn from(error: zip::result::ZipError) -> Self {
        Self::Zip(error)
    }
}

/// One file waiting to be placed: its bytes are already read.
struct Candidate {
    source: String,
    kind: ResourceKind,
    file_name: String,
    bytes: Vec<u8>,
}

/// Where a file ended up. `name` may carry a numeric suffix.
enum Placement {
    Added(String),
    Skipped(String),
}

/// Imports a `.kpp` or `.bundle` file, chosen by its extension.
pub fn import_file(source: &Path, targets: ImportTargets<'_>) -> Result<ImportReport, ImportError> {
    let file_name = source.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    if file_name.ends_with(PRESET_EXTENSION) {
        import_kpp(source, targets)
    } else if file_name.ends_with(BUNDLE_EXTENSION) {
        import_bundle(source, targets)
    } else {
        Err(ImportError::UnsupportedFile(file_name.to_string()))
    }
}

/// Imports a file the webview sent as bytes (a picked file has no path there). The bytes go to a new
/// folder in the system temp dir, are imported like a path, and that folder is removed again.
/// `file_name` must be a plain name with a `.kpp` or `.bundle` extension, checked before anything is written.
pub fn import_bytes(file_name: &str, bytes: &[u8], targets: ImportTargets<'_>) -> Result<ImportReport, ImportError> {
    let is_plain = !file_name.is_empty() && !file_name.starts_with('.') && !file_name.contains(['/', '\\', '\0']);
    if !is_plain || !(file_name.ends_with(PRESET_EXTENSION) || file_name.ends_with(BUNDLE_EXTENSION)) {
        return Err(ImportError::UnsupportedFile(file_name.to_string()));
    }
    static STAGING_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let unique = STAGING_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let staging = std::env::temp_dir().join(format!("laya-import-{}-{unique}", std::process::id()));
    fs::create_dir_all(&staging)?;
    let result = fs::write(staging.join(file_name), bytes)
        .map_err(ImportError::from)
        .and_then(|()| import_file(&staging.join(file_name), targets));
    let _ = fs::remove_dir_all(&staging);
    result
}

/// Imports one preset file. Its tip and pattern are not in the file, so nothing else is copied.
fn import_kpp(source: &Path, targets: ImportTargets<'_>) -> Result<ImportReport, ImportError> {
    let file_name = source.file_name().and_then(|name| name.to_str()).unwrap_or_default().to_string();
    let mut report = ImportReport::default();
    match read_capped(File::open(source)?, MAX_FILE_BYTES)? {
        Some(bytes) => {
            let candidate = Candidate { source: file_name.clone(), kind: ResourceKind::Preset, file_name, bytes };
            place_candidate(candidate, targets, &mut report);
        }
        None => report.warnings.push(too_large(&file_name)),
    }
    Ok(report)
}

/// Imports every preset, brush and pattern in a `.bundle` zip.
fn import_bundle(source: &Path, targets: ImportTargets<'_>) -> Result<ImportReport, ImportError> {
    let bundle_name = source.file_name().and_then(|name| name.to_str()).unwrap_or_default().to_string();
    let mut archive = zip::ZipArchive::new(File::open(source)?)?;
    let mut report = ImportReport::default();
    for index in 0..archive.len() {
        let mut entry = match archive.by_index(index) {
            Ok(entry) => entry,
            Err(error) => {
                report.warnings.push(ImportWarning { source: format!("{bundle_name} #{index}"), message: error.to_string() });
                continue;
            }
        };
        let Some((kind, file_name)) = classify(entry.name()).map(|(kind, name)| (kind, name.to_string())) else {
            continue;
        };
        let entry_name = entry.name().to_string();
        match read_capped(&mut entry, MAX_FILE_BYTES) {
            Ok(Some(bytes)) => {
                let candidate = Candidate { source: entry_name, kind, file_name, bytes };
                place_candidate(candidate, targets, &mut report);
            }
            Ok(None) => report.warnings.push(too_large(&entry_name)),
            Err(error) => report.warnings.push(ImportWarning { source: entry_name, message: error.to_string() }),
        }
    }
    Ok(report)
}

/// The folder an entry belongs to and its bare file name. Only a file directly inside one of the three
/// folders counts: subfolders, `..` parts, hidden names, empty names and names with NUL are ignored (`None`).
/// Krita bundles keep their resources flat, so a resource in a subfolder is not imported.
fn classify(entry_name: &str) -> Option<(ResourceKind, &str)> {
    let mut parts = entry_name.rsplit(['/', '\\']);
    let file_name = parts.next()?;
    let folder = parts.next()?;
    if file_name.is_empty() || file_name.starts_with('.') || file_name.contains('\0') {
        return None;
    }
    let kind = match folder {
        PRESET_FOLDER => ResourceKind::Preset,
        BRUSH_FOLDER => ResourceKind::Brush,
        PATTERN_FOLDER => ResourceKind::Pattern,
        _ => return None,
    };
    Some((kind, file_name))
}

/// Reads at most `limit` bytes. `None` means the data is longer than `limit`.
fn read_capped(reader: impl Read, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= limit).then_some(bytes))
}

fn too_large(source: &str) -> ImportWarning {
    let message = format!("larger than {} MiB, skipped", MAX_FILE_BYTES / (1024 * 1024));
    ImportWarning { source: source.to_string(), message }
}

fn target_folder<'a>(kind: ResourceKind, targets: ImportTargets<'a>) -> &'a Path {
    match kind {
        ResourceKind::Preset => targets.presets,
        ResourceKind::Brush => targets.brushes,
        ResourceKind::Pattern => targets.patterns,
    }
}

/// Checks and places one file. Problems become warnings, so the rest of the import continues.
fn place_candidate(candidate: Candidate, targets: ImportTargets<'_>, report: &mut ImportReport) {
    if candidate.kind == ResourceKind::Preset {
        if let Err(message) = check_preset(&candidate.file_name, &candidate.bytes) {
            report.warnings.push(ImportWarning { source: candidate.source, message });
            return;
        }
    }
    let folder = target_folder(candidate.kind, targets);
    let placement = match place(folder, &candidate.file_name, &candidate.bytes) {
        Ok(placement) => placement,
        Err(error) => {
            report.warnings.push(ImportWarning { source: candidate.source, message: error.to_string() });
            return;
        }
    };
    let (final_name, is_added) = match placement {
        Placement::Added(name) => (name, true),
        Placement::Skipped(name) => (name, false),
    };
    if candidate.kind != ResourceKind::Preset && final_name != candidate.file_name {
        let message = format!(
            "{} was stored as {final_name}, so presets that name {} will not find it",
            candidate.file_name, candidate.file_name
        );
        report.warnings.push(ImportWarning { source: candidate.source.clone(), message });
    }
    let imported = ImportedFile { kind: candidate.kind, file_name: final_name };
    if is_added {
        report.added.push(imported);
    } else {
        report.skipped.push(imported);
    }
}

/// A preset must have a valid `.kpp` name and parse as a Krita preset.
fn check_preset(file_name: &str, bytes: &[u8]) -> Result<(), String> {
    validate_id(file_name).map_err(|error| error.to_string())?;
    KppDocument::parse(bytes).map(|_| ()).map_err(|error| error.to_string())
}

/// Stores `bytes` as `file_name` in `dir`, or under the first numbered name that is free or
/// already holds the same bytes. The bytes are written to a hidden temp file first. Then
/// `hard_link` claims the name, and it fails rather than replacing an existing file.
fn place(dir: &Path, file_name: &str, bytes: &[u8]) -> io::Result<Placement> {
    let temp = dir.join(format!("{TEMP_NAME_PREFIX}{}.tmp", std::process::id()));
    fs::write(&temp, bytes)?;
    let result = claim_name(dir, file_name, &temp, bytes);
    let _ = fs::remove_file(&temp);
    result
}

fn claim_name(dir: &Path, file_name: &str, temp: &Path, bytes: &[u8]) -> io::Result<Placement> {
    let mut suffix = 0;
    loop {
        let candidate = numbered_name(file_name, suffix);
        let path = dir.join(&candidate);
        match fs::hard_link(temp, &path) {
            Ok(()) => return Ok(Placement::Added(candidate)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read(&path)? == bytes {
                    return Ok(Placement::Skipped(candidate));
                }
            }
            Err(error) => return Err(error),
        }
        suffix += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset_store::test_support::{sample, TestDir};
    use std::io::Write;
    use std::path::PathBuf;
    use zip::write::SimpleFileOptions;

    /// Builds a zip in memory from `(entry name, bytes)` pairs.
    fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            writer.start_file(*name, SimpleFileOptions::default()).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    /// Writes `bytes` to `<dir>/<name>` and returns the path.
    fn write_source(dir: &TestDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    /// The three destination folders inside a fresh test folder.
    struct Folders {
        root: TestDir,
        presets: PathBuf,
        brushes: PathBuf,
        patterns: PathBuf,
    }

    impl Folders {
        fn new(name: &str) -> Self {
            let root = TestDir::new(name);
            let folder = |sub: &str| root.path().join(sub);
            let folders = Self {
                presets: folder(PRESET_FOLDER),
                brushes: folder(BRUSH_FOLDER),
                patterns: folder(PATTERN_FOLDER),
                root,
            };
            for dir in [&folders.presets, &folders.brushes, &folders.patterns] {
                fs::create_dir_all(dir).unwrap();
            }
            folders
        }

        fn targets(&self) -> ImportTargets<'_> {
            ImportTargets { presets: &self.presets, brushes: &self.brushes, patterns: &self.patterns }
        }

        fn file(&self, folder: &str, name: &str) -> Vec<u8> {
            fs::read(self.root.path().join(folder).join(name)).unwrap()
        }

        fn exists(&self, folder: &str, name: &str) -> bool {
            self.root.path().join(folder).join(name).exists()
        }

        fn put(&self, folder: &str, name: &str, bytes: &[u8]) {
            fs::write(self.root.path().join(folder).join(name), bytes).unwrap();
        }

        /// Names in one folder, sorted.
        fn names_in(&self, folder: &str) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.root.path().join(folder))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    fn names(files: &[ImportedFile]) -> Vec<&str> {
        files.iter().map(|file| file.file_name.as_str()).collect()
    }

    fn warning_sources(report: &ImportReport) -> Vec<&str> {
        report.warnings.iter().map(|warning| warning.source.as_str()).collect()
    }

    #[test]
    fn preset_import_adds_a_kpp_file_under_its_own_name() {
        let folders = Folders::new("kpp_add");
        let source = write_source(&folders.root, "Ink.kpp", &sample());
        let report = import_file(&source, folders.targets()).unwrap();
        assert_eq!(names(&report.added), ["Ink.kpp"]);
        assert!(report.skipped.is_empty());
        assert!(report.warnings.is_empty());
        assert_eq!(folders.file(PRESET_FOLDER, "Ink.kpp"), sample());
    }

    #[test]
    fn preset_import_skips_a_byte_identical_file() {
        let folders = Folders::new("kpp_identical");
        folders.put(PRESET_FOLDER, "Ink.kpp", &sample());
        let source = write_source(&folders.root, "Ink.kpp", &sample());
        let report = import_file(&source, folders.targets()).unwrap();
        assert!(report.added.is_empty());
        assert_eq!(names(&report.skipped), ["Ink.kpp"]);
        assert!(!folders.exists(PRESET_FOLDER, "Ink-1.kpp"));
    }

    #[test]
    fn preset_import_never_overwrites_a_different_file_and_suffixes_instead() {
        let folders = Folders::new("kpp_different");
        folders.put(PRESET_FOLDER, "Ink.kpp", b"mine");
        let source = write_source(&folders.root, "Ink.kpp", &sample());
        let report = import_file(&source, folders.targets()).unwrap();
        assert_eq!(names(&report.added), ["Ink-1.kpp"]);
        assert_eq!(folders.file(PRESET_FOLDER, "Ink.kpp"), b"mine");
        assert_eq!(folders.file(PRESET_FOLDER, "Ink-1.kpp"), sample());
    }

    #[test]
    fn preset_import_repeated_with_the_same_content_adds_nothing_new() {
        let folders = Folders::new("kpp_repeat");
        folders.put(PRESET_FOLDER, "Ink.kpp", b"mine");
        let source = write_source(&folders.root, "Ink.kpp", &sample());
        import_file(&source, folders.targets()).unwrap();
        let second = import_file(&source, folders.targets()).unwrap();
        assert!(second.added.is_empty());
        assert_eq!(names(&second.skipped), ["Ink-1.kpp"]);
        assert!(!folders.exists(PRESET_FOLDER, "Ink-2.kpp"));
    }

    #[test]
    fn preset_import_skips_an_unreadable_kpp_with_a_warning() {
        let folders = Folders::new("kpp_broken");
        let source = write_source(&folders.root, "Broken.kpp", b"not a png");
        let report = import_file(&source, folders.targets()).unwrap();
        assert!(report.added.is_empty());
        assert_eq!(warning_sources(&report), ["Broken.kpp"]);
        assert!(!folders.exists(PRESET_FOLDER, "Broken.kpp"));
    }

    #[test]
    fn preset_import_reports_a_missing_source_as_an_error() {
        let folders = Folders::new("kpp_missing");
        let source = folders.root.path().join("Nope.kpp");
        assert!(matches!(import_file(&source, folders.targets()), Err(ImportError::Io(_))));
    }

    #[test]
    fn preset_import_rejects_other_file_types() {
        let folders = Folders::new("unsupported");
        let source = write_source(&folders.root, "notes.txt", b"hi");
        assert!(matches!(import_file(&source, folders.targets()), Err(ImportError::UnsupportedFile(_))));
    }

    #[test]
    fn preset_import_bundle_adds_presets_brushes_and_patterns() {
        let folders = Folders::new("bundle_add");
        let bundle = zip_bytes(&[
            ("paintoppresets/Ink.kpp", &sample()),
            ("brushes/chalk.gbr", b"tip"),
            ("patterns/paper.pat", b"pattern"),
        ]);
        let source = write_source(&folders.root, "set.bundle", &bundle);
        let report = import_file(&source, folders.targets()).unwrap();
        assert_eq!(report.added.len(), 3);
        assert!(report.warnings.is_empty());
        assert!(report.added.contains(&ImportedFile { kind: ResourceKind::Preset, file_name: "Ink.kpp".into() }));
        assert!(report.added.contains(&ImportedFile { kind: ResourceKind::Brush, file_name: "chalk.gbr".into() }));
        assert!(report.added.contains(&ImportedFile { kind: ResourceKind::Pattern, file_name: "paper.pat".into() }));
        assert_eq!(folders.file(PRESET_FOLDER, "Ink.kpp"), sample());
        assert_eq!(folders.file(BRUSH_FOLDER, "chalk.gbr"), b"tip");
        assert_eq!(folders.file(PATTERN_FOLDER, "paper.pat"), b"pattern");
    }

    #[test]
    fn preset_import_bundle_skips_identical_resources_and_suffixes_different_ones() {
        let folders = Folders::new("bundle_same");
        folders.put(BRUSH_FOLDER, "chalk.gbr", b"tip");
        folders.put(PATTERN_FOLDER, "paper.pat", b"old");
        let bundle = zip_bytes(&[("brushes/chalk.gbr", b"tip"), ("patterns/paper.pat", b"new")]);
        let source = write_source(&folders.root, "set.bundle", &bundle);
        let report = import_file(&source, folders.targets()).unwrap();
        assert_eq!(names(&report.skipped), ["chalk.gbr"]);
        assert_eq!(names(&report.added), ["paper-1.pat"]);
        assert_eq!(folders.file(PATTERN_FOLDER, "paper.pat"), b"old");
        assert_eq!(warning_sources(&report), ["patterns/paper.pat"]);
    }

    #[test]
    fn preset_import_warns_on_a_renamed_tip_or_pattern_and_leaves_the_preset_alone() {
        let folders = Folders::new("bundle_renamed");
        folders.put(BRUSH_FOLDER, "chalk.png", b"other tip");
        let bundle = zip_bytes(&[("paintoppresets/Ink.kpp", &sample()), ("brushes/chalk.png", b"tip")]);
        let source = write_source(&folders.root, "set.bundle", &bundle);
        let report = import_file(&source, folders.targets()).unwrap();
        assert_eq!(names(&report.added), ["Ink.kpp", "chalk-1.png"]);
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].message.contains("chalk.png"));
        assert!(report.warnings[0].message.contains("chalk-1.png"));
        assert_eq!(folders.file(PRESET_FOLDER, "Ink.kpp"), sample());
    }

    #[test]
    fn preset_import_bundle_skips_a_bad_preset_and_keeps_the_others() {
        let folders = Folders::new("bundle_bad_preset");
        let bundle = zip_bytes(&[
            ("paintoppresets/Broken.kpp", b"junk"),
            ("paintoppresets/Ink.kpp", &sample()),
            ("paintoppresets/Notes.txt", b"hi"),
        ]);
        let source = write_source(&folders.root, "set.bundle", &bundle);
        let report = import_file(&source, folders.targets()).unwrap();
        assert_eq!(names(&report.added), ["Ink.kpp"]);
        assert_eq!(warning_sources(&report), ["paintoppresets/Broken.kpp", "paintoppresets/Notes.txt"]);
        assert!(!folders.exists(PRESET_FOLDER, "Broken.kpp"));
    }

    #[test]
    fn preset_import_bundle_writes_only_bare_names_inside_the_folders() {
        let folders = Folders::new("bundle_traversal");
        let bundle = zip_bytes(&[
            ("brushes/../../escape.png", b"x"),
            ("brushes/sub/../../escape2.png", b"x"),
            ("brushes\\..\\escape3.png", b"x"),
            ("paintoppresets/../escape.kpp", &sample()),
            ("/brushes/absolute.png", b"abs"),
            ("brushes/safe.png", b"ok"),
        ]);
        let source = write_source(&folders.root, "set.bundle", &bundle);
        let report = import_file(&source, folders.targets()).unwrap();
        assert_eq!(names(&report.added), ["absolute.png", "safe.png"]);
        assert!(report.warnings.is_empty());
        assert_eq!(folders.names_in(BRUSH_FOLDER), ["absolute.png", "safe.png"]);
        assert!(folders.names_in(PRESET_FOLDER).is_empty());
        let mut outside = folders.names_in("");
        outside.sort();
        assert_eq!(outside, [BRUSH_FOLDER, PRESET_FOLDER, PATTERN_FOLDER, "set.bundle"]);
    }

    #[test]
    fn preset_import_bundle_ignores_hidden_names_and_other_folders() {
        let folders = Folders::new("bundle_hidden");
        let bundle = zip_bytes(&[
            ("brushes/.hidden.png", b"x"),
            ("paintoppresets/._Ink.kpp", &sample()),
            ("__MACOSX/brushes/._chalk.png", b"x"),
            ("brushes/sub/deep.png", b"x"),
            ("profiles/color.icc", b"x"),
            ("brushes/", b""),
            ("index.xml", b"<x/>"),
        ]);
        let source = write_source(&folders.root, "set.bundle", &bundle);
        let report = import_file(&source, folders.targets()).unwrap();
        assert!(report.added.is_empty());
        assert!(report.skipped.is_empty());
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn preset_import_bundle_that_is_not_a_zip_is_an_error() {
        let folders = Folders::new("bundle_not_zip");
        let source = write_source(&folders.root, "set.bundle", b"plain text");
        assert!(matches!(import_file(&source, folders.targets()), Err(ImportError::Zip(_))));
    }

    #[test]
    fn preset_import_read_capped_stops_at_the_limit() {
        assert_eq!(read_capped(&b"abcdef"[..], 6).unwrap(), Some(b"abcdef".to_vec()));
        assert_eq!(read_capped(&b"abcdef"[..], 5).unwrap(), None);
        assert_eq!(read_capped(&b""[..], 0).unwrap(), Some(Vec::new()));
        assert_eq!(read_capped(&b"a"[..], 0).unwrap(), None);
    }

    #[test]
    fn preset_import_classify_takes_only_the_bare_name_of_the_three_folders() {
        assert_eq!(classify("paintoppresets/Ink.kpp"), Some((ResourceKind::Preset, "Ink.kpp")));
        assert_eq!(classify("bundle/brushes/chalk.gbr"), Some((ResourceKind::Brush, "chalk.gbr")));
        assert_eq!(classify("patterns\\paper.pat"), Some((ResourceKind::Pattern, "paper.pat")));
        assert_eq!(classify("brushes/../chalk.gbr"), None);
        assert_eq!(classify("brushes/.chalk.gbr"), None);
        assert_eq!(classify("brushes/"), None);
        assert_eq!(classify("brushes/a\0b.png"), None);
        assert_eq!(classify("chalk.gbr"), None);
        assert_eq!(classify("profiles/color.icc"), None);
    }

    #[test]
    fn classify_keeps_names_with_spaces() {
        assert_eq!(classify("brushes/My Tip.gbr"), Some((ResourceKind::Brush, "My Tip.gbr")));
        assert_eq!(classify("paintoppresets/Soft Ink.kpp"), Some((ResourceKind::Preset, "Soft Ink.kpp")));
    }

    #[test]
    fn import_bytes_stores_a_picked_preset_like_a_path_import() {
        let folders = Folders::new("bytes_add");
        let report = import_bytes("Picked.kpp", &sample(), folders.targets()).unwrap();
        assert_eq!(names(&report.added), ["Picked.kpp"]);
        assert_eq!(folders.file(PRESET_FOLDER, "Picked.kpp"), sample());
    }

    #[test]
    fn import_bytes_rejects_bad_names_before_writing() {
        let folders = Folders::new("bytes_bad_name");
        for name in ["../Ink.kpp", "sub/Ink.kpp", ".Ink.kpp", "notes.txt", ""] {
            assert!(matches!(import_bytes(name, &sample(), folders.targets()), Err(ImportError::UnsupportedFile(_))), "{name}");
        }
        assert!(folders.names_in(PRESET_FOLDER).is_empty());
    }

    #[test]
    fn preset_import_placed_files_leave_no_temp_file_behind() {
        let folders = Folders::new("temp_cleanup");
        let bundle = zip_bytes(&[("brushes/chalk.gbr", b"tip"), ("brushes/chalk2.gbr", b"tip")]);
        let source = write_source(&folders.root, "set.bundle", &bundle);
        import_file(&source, folders.targets()).unwrap();
        let leftovers: Vec<String> = folders.names_in(BRUSH_FOLDER).into_iter().filter(|name| name.starts_with(TEMP_NAME_PREFIX)).collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }
}
