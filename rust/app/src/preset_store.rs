//! Brush preset files (`.kpp`) in one folder: list, overwrite, save as new, delete.
//!
//! A preset id is the file name inside the folder, e.g. `Ink.kpp`. Ids are
//! checked so they can only name a plain `.kpp` file directly in that folder.
//! Overwrites keep the old file in `.history/`; deletes move files to `.deleted/`.

use sketch_core::brush::kpp::{KppDocument, KppError, KppSettings};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const EXTENSION: &str = ".kpp";
const HISTORY_DIR: &str = ".history";
pub const DELETED_DIR: &str = ".deleted";

#[derive(Debug)]
pub enum PresetError {
    InvalidId(String),
    Io(io::Error),
    Kpp(KppError),
}

impl fmt::Display for PresetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId(id) => write!(formatter, "invalid preset id {id:?}"),
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Kpp(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for PresetError {}

impl From<io::Error> for PresetError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<KppError> for PresetError {
    fn from(error: KppError) -> Self {
        Self::Kpp(error)
    }
}

/// A file in the presets folder that could not be read as a preset.
#[derive(Debug)]
pub struct PresetWarning {
    pub id: String,
    pub message: String,
}

/// Result of `list`: readable presets sorted by id, plus the files that failed.
#[derive(Debug)]
pub struct PresetList {
    pub presets: Vec<(String, KppDocument)>,
    pub warnings: Vec<PresetWarning>,
}

/// Accepts only `<name>.kpp` with no path separators and no leading dot.
pub fn validate_id(id: &str) -> Result<(), PresetError> {
    let has_stem = id.strip_suffix(EXTENSION).is_some_and(|stem| !stem.is_empty());
    let is_plain_name = !id.starts_with('.') && !id.contains(['/', '\\', '\0']);
    if has_stem && is_plain_name {
        Ok(())
    } else {
        Err(PresetError::InvalidId(id.to_string()))
    }
}

/// The file name without `.kpp`. Only call on ids that passed `validate_id`.
fn stem_of(id: &str) -> &str {
    id.strip_suffix(EXTENSION).unwrap_or(id)
}

fn preset_path(dir: &Path, id: &str) -> Result<PathBuf, PresetError> {
    validate_id(id)?;
    Ok(dir.join(id))
}

/// Every readable-looking `.kpp` file name in `dir`, sorted. Hidden files and folders are skipped.
fn preset_file_ids(dir: &Path) -> Result<Vec<String>, PresetError> {
    let mut ids = Vec::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        let Some(id) = name.to_str() else { continue };
        if validate_id(id).is_ok() && dir.join(id).is_file() {
            ids.push(id.to_string());
        }
    }
    ids.sort();
    Ok(ids)
}

/// Parses the preset `id` in `dir`.
pub fn load(dir: &Path, id: &str) -> Result<KppDocument, PresetError> {
    let bytes = fs::read(preset_path(dir, id)?)?;
    Ok(KppDocument::parse(&bytes)?)
}

/// Loads every preset in `dir`. Files that fail to parse become warnings and are left alone.
pub fn list(dir: &Path) -> Result<PresetList, PresetError> {
    let mut result = PresetList { presets: Vec::new(), warnings: Vec::new() };
    for id in preset_file_ids(dir)? {
        match load(dir, &id) {
            Ok(document) => result.presets.push((id, document)),
            Err(error) => result.warnings.push(PresetWarning { id, message: error.to_string() }),
        }
    }
    Ok(result)
}

/// Applies `settings` to preset `id`. The old file is copied to `.history/` before the write.
pub fn overwrite(dir: &Path, id: &str, settings: &KppSettings) -> Result<(), PresetError> {
    let path = preset_path(dir, id)?;
    let mut document = load(dir, id)?;
    document.apply(settings)?;
    let history_dir = dir.join(HISTORY_DIR);
    fs::create_dir_all(&history_dir)?;
    let history_id = unused_id(&history_dir, stem_of(id));
    fs::copy(&path, history_dir.join(history_id))?;
    write_atomic(&path, &document.to_bytes())?;
    Ok(())
}

/// Copies `source_id` with `settings` applied to `<new_file_stem>.kpp` and returns the new id.
/// The source is not changed. An existing file is never replaced: a numeric suffix is added.
pub fn save_new(
    dir: &Path,
    source_id: &str,
    new_file_stem: &str,
    settings: &KppSettings,
) -> Result<String, PresetError> {
    validate_id(&format!("{new_file_stem}{EXTENSION}"))?;
    let mut document = load(dir, source_id)?;
    document.apply(settings)?;
    let new_id = unused_id(dir, new_file_stem);
    write_atomic(&dir.join(&new_id), &document.to_bytes())?;
    Ok(new_id)
}

/// Writes `document` as a new `<stem>.kpp` in `dir` and returns its id. An existing file is never replaced.
pub fn create(dir: &Path, stem: &str, document: &KppDocument) -> Result<String, PresetError> {
    validate_id(&format!("{stem}{EXTENSION}"))?;
    fs::create_dir_all(dir)?;
    let new_id = unused_id(dir, stem);
    write_atomic(&dir.join(&new_id), &document.to_bytes())?;
    Ok(new_id)
}

/// Moves preset `id` from `dir` into `target_dir` (created if missing) under an unused name. Returns the name used.
/// Nothing is unlinked: the file keeps its bytes.
pub fn move_to(dir: &Path, id: &str, target_dir: &Path) -> Result<String, PresetError> {
    let path = preset_path(dir, id)?;
    fs::create_dir_all(target_dir)?;
    let new_id = unused_id(target_dir, stem_of(id));
    fs::rename(path, target_dir.join(&new_id))?;
    Ok(new_id)
}

/// Moves preset `id` into `.deleted/`. An earlier deleted file with the same name is kept.
pub fn delete(dir: &Path, id: &str) -> Result<(), PresetError> {
    let path = preset_path(dir, id)?;
    let deleted_dir = dir.join(DELETED_DIR);
    fs::create_dir_all(&deleted_dir)?;
    let deleted_id = unused_id(&deleted_dir, stem_of(id));
    fs::rename(path, deleted_dir.join(deleted_id))?;
    Ok(())
}

/// `<stem>.kpp`, or `<stem>-1.kpp`, `<stem>-2.kpp`, ... for the first name not yet used in `folder`.
fn unused_id(folder: &Path, stem: &str) -> String {
    let file_name = format!("{stem}{EXTENSION}");
    let mut suffix = 0;
    loop {
        let id = numbered_name(&file_name, suffix);
        if !folder.join(&id).exists() {
            return id;
        }
        suffix += 1;
    }
}

/// `file_name` for suffix 0, otherwise the name with `-<suffix>` before the extension:
/// `Ink.kpp` gives `Ink-1.kpp`, `chalk.png` gives `chalk-2.png`, `tip` gives `tip-1`.
/// The extension starts at the last dot, so a leading dot is part of the stem.
pub(crate) fn numbered_name(file_name: &str, suffix: u32) -> String {
    if suffix == 0 {
        return file_name.to_string();
    }
    let (stem, extension) = match file_name.rfind('.') {
        Some(dot) if dot > 0 => file_name.split_at(dot),
        _ => (file_name, ""),
    };
    format!("{stem}-{suffix}{extension}")
}

/// Writes `bytes` to a hidden temp file beside `target`, then renames it over `target`.
/// A reader sees either the old file or the new one, never a partial write.
fn write_atomic(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let file_name = target.file_name().unwrap_or_default().to_string_lossy();
    let temp = target.with_file_name(format!(".{file_name}.tmp"));
    let result = fs::write(&temp, bytes).and_then(|()| fs::rename(&temp, target));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::test_support::{sample, TestDir};

    fn settings_named(dir: &Path, id: &str, name: &str) -> KppSettings {
        let mut settings = load(dir, id).unwrap().settings().unwrap();
        settings.name = name.to_string();
        settings
    }

    fn name_of(dir: &Path, id: &str) -> String {
        load(dir, id).unwrap().settings().unwrap().name
    }

    #[test]
    fn validate_id_accepts_plain_kpp_names() {
        assert!(validate_id("Ink.kpp").is_ok());
        assert!(validate_id("Ink Copy-1.kpp").is_ok());
    }

    #[test]
    fn validate_id_rejects_bad_ids() {
        for id in ["", ".kpp", ".Ink.kpp", "../Ink.kpp", "sub/Ink.kpp", "..\\Ink.kpp", "Ink\0.kpp", "Ink", "Ink.txt", "Ink.kpp.bak"] {
            assert!(matches!(validate_id(id), Err(PresetError::InvalidId(_))), "accepted {id:?}");
        }
    }

    #[test]
    fn bad_ids_never_touch_the_folder() {
        let dir = TestDir::new("bad_ids");
        fs::write(dir.path().join("Ink.kpp"), sample()).unwrap();
        assert!(matches!(load(dir.path(), "../preset_store_outside.kpp"), Err(PresetError::InvalidId(_))));
        assert!(matches!(delete(dir.path(), ".Ink.kpp"), Err(PresetError::InvalidId(_))));
        assert!(matches!(delete(dir.path(), "../x.kpp"), Err(PresetError::InvalidId(_))));
        let settings = load(dir.path(), "Ink.kpp").unwrap().settings().unwrap();
        assert!(matches!(overwrite(dir.path(), "sub/Ink.kpp", &settings), Err(PresetError::InvalidId(_))));
        assert!(matches!(save_new(dir.path(), "../Ink.kpp", "x", &settings), Err(PresetError::InvalidId(_))));
        assert!(matches!(save_new(dir.path(), "Ink.kpp", "../x", &settings), Err(PresetError::InvalidId(_))));
        assert!(matches!(save_new(dir.path(), "Ink.kpp", ".hidden", &settings), Err(PresetError::InvalidId(_))));
        assert!(matches!(save_new(dir.path(), "Ink.kpp", "", &settings), Err(PresetError::InvalidId(_))));
        assert_eq!(fs::read(dir.path().join("Ink.kpp")).unwrap(), sample());
    }

    #[test]
    fn list_sorts_presets_and_skips_hidden_files_and_folders() {
        let dir = TestDir::new("list");
        fs::write(dir.path().join("Zed.kpp"), sample()).unwrap();
        fs::write(dir.path().join("Ink.kpp"), sample()).unwrap();
        fs::write(dir.path().join(".Hidden.kpp"), sample()).unwrap();
        fs::write(dir.path().join("notes.txt"), b"hi").unwrap();
        fs::create_dir(dir.path().join("Folder.kpp")).unwrap();
        let list = list(dir.path()).unwrap();
        let ids: Vec<&str> = list.presets.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["Ink.kpp", "Zed.kpp"]);
        assert!(list.warnings.is_empty());
    }

    #[test]
    fn list_reports_unreadable_files_as_warnings_and_leaves_them_alone() {
        let dir = TestDir::new("broken");
        fs::write(dir.path().join("Ink.kpp"), sample()).unwrap();
        fs::write(dir.path().join("Broken.kpp"), b"not a png").unwrap();
        let list = list(dir.path()).unwrap();
        assert_eq!(list.presets.len(), 1);
        assert_eq!(list.warnings.len(), 1);
        assert_eq!(list.warnings[0].id, "Broken.kpp");
        assert!(!list.warnings[0].message.is_empty());
        assert_eq!(fs::read(dir.path().join("Broken.kpp")).unwrap(), b"not a png");
        assert!(!dir.path().join(HISTORY_DIR).exists());
    }

    #[cfg(unix)]
    #[test]
    fn permission_denied_file_is_a_warning_and_is_not_changed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("permission");
        let path = dir.path().join("Locked.kpp");
        fs::write(&path, sample()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&path).is_ok() {
            // Running as root: permissions do not block reads, so there is nothing to test.
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            return;
        }
        let list = list(dir.path()).unwrap();
        assert!(list.presets.is_empty());
        assert_eq!(list.warnings[0].id, "Locked.kpp");
        assert!(matches!(load(dir.path(), "Locked.kpp"), Err(PresetError::Io(_))));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), sample());
    }

    #[test]
    fn missing_file_is_a_not_found_error_for_every_action() {
        let dir = TestDir::new("missing");
        let settings = KppDocument::parse(&sample()).unwrap().settings().unwrap();
        for result in [
            load(dir.path(), "Nope.kpp").map(|_| ()),
            overwrite(dir.path(), "Nope.kpp", &settings),
            save_new(dir.path(), "Nope.kpp", "Copy", &settings).map(|_| ()),
            delete(dir.path(), "Nope.kpp"),
        ] {
            match result {
                Err(PresetError::Io(error)) => assert_eq!(error.kind(), io::ErrorKind::NotFound),
                other => panic!("expected NotFound, got {other:?}"),
            }
        }
        assert!(!dir.path().join(HISTORY_DIR).exists());
        assert!(!dir.path().join("Copy.kpp").exists());
    }

    #[test]
    fn corrupt_file_fails_to_load_without_changes() {
        let dir = TestDir::new("corrupt");
        fs::write(dir.path().join("Bad.kpp"), b"junk").unwrap();
        let settings = KppDocument::parse(&sample()).unwrap().settings().unwrap();
        assert!(matches!(overwrite(dir.path(), "Bad.kpp", &settings), Err(PresetError::Kpp(_))));
        assert!(matches!(save_new(dir.path(), "Bad.kpp", "Copy", &settings), Err(PresetError::Kpp(_))));
        assert_eq!(fs::read(dir.path().join("Bad.kpp")).unwrap(), b"junk");
        assert!(!dir.path().join("Copy.kpp").exists());
        assert!(!dir.path().join(HISTORY_DIR).exists());
    }

    #[test]
    fn overwrite_applies_settings_and_keeps_every_old_version_in_history() {
        let dir = TestDir::new("overwrite");
        fs::write(dir.path().join("Ink.kpp"), sample()).unwrap();
        let original_name = name_of(dir.path(), "Ink.kpp");
        let renamed = settings_named(dir.path(), "Ink.kpp", "Renamed");
        overwrite(dir.path(), "Ink.kpp", &renamed).unwrap();
        assert_eq!(name_of(dir.path(), "Ink.kpp"), "Renamed");
        assert_eq!(fs::read(dir.path().join(HISTORY_DIR).join("Ink.kpp")).unwrap(), sample());

        let again = settings_named(dir.path(), "Ink.kpp", "Again");
        overwrite(dir.path(), "Ink.kpp", &again).unwrap();
        assert_eq!(name_of(dir.path(), "Ink.kpp"), "Again");
        let history = dir.path().join(HISTORY_DIR);
        assert_eq!(name_of(&history, "Ink.kpp"), original_name);
        assert_eq!(name_of(&history, "Ink-1.kpp"), "Renamed");
        assert!(!dir.path().join(".Ink.kpp.tmp").exists());
    }

    #[test]
    fn save_new_copies_the_source_and_never_overwrites() {
        let dir = TestDir::new("save_new");
        fs::write(dir.path().join("Ink.kpp"), sample()).unwrap();
        let copy = settings_named(dir.path(), "Ink.kpp", "Copy");
        assert_eq!(save_new(dir.path(), "Ink.kpp", "Ink Copy", &copy).unwrap(), "Ink Copy.kpp");
        assert_eq!(save_new(dir.path(), "Ink.kpp", "Ink Copy", &copy).unwrap(), "Ink Copy-1.kpp");
        assert_eq!(save_new(dir.path(), "Ink.kpp", "Ink", &copy).unwrap(), "Ink-1.kpp");
        assert_eq!(name_of(dir.path(), "Ink Copy.kpp"), "Copy");
        assert_eq!(name_of(dir.path(), "Ink Copy-1.kpp"), "Copy");
        assert_eq!(fs::read(dir.path().join("Ink.kpp")).unwrap(), sample());
    }

    #[test]
    fn delete_moves_files_into_deleted_without_clobbering() {
        let dir = TestDir::new("delete");
        fs::write(dir.path().join("Ink.kpp"), sample()).unwrap();
        delete(dir.path(), "Ink.kpp").unwrap();
        assert!(!dir.path().join("Ink.kpp").exists());
        assert_eq!(fs::read(dir.path().join(DELETED_DIR).join("Ink.kpp")).unwrap(), sample());

        fs::write(dir.path().join("Ink.kpp"), b"second").unwrap();
        delete(dir.path(), "Ink.kpp").unwrap();
        assert_eq!(fs::read(dir.path().join(DELETED_DIR).join("Ink.kpp")).unwrap(), sample());
        assert_eq!(fs::read(dir.path().join(DELETED_DIR).join("Ink-1.kpp")).unwrap(), b"second");
    }
}

/// Fixtures shared by the preset tests in this crate.
#[cfg(test)]
pub(crate) mod test_support {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    /// The checked-in sample, with its keyword changed from `Preset` to the lowercase
    /// `preset` that the reader matches. Same length, so the chunk layout is unchanged.
    pub(crate) fn sample() -> Vec<u8> {
        let mut bytes = include_bytes!("../../../ui/engine/brush/__fixtures__/sample.kpp").to_vec();
        let keyword = bytes.windows(6).position(|window| window == b"Preset").unwrap();
        bytes[keyword] = b'p';
        bytes
    }

    /// A unique folder under the system temp dir, removed on drop.
    pub(crate) struct TestDir(PathBuf);

    impl TestDir {
        pub(crate) fn new(name: &str) -> Self {
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let path = std::env::temp_dir().join(format!("preset_test_{name}_{}_{nanos}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
