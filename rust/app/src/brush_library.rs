//! Brush library folders, favourites and collapse state, kept in `brush_library.json` beside the
//! resources folders. The `.kpp` files are never changed by moves: folder membership is stored here, by file name.
//!
//! Folders the library shows without a record: Favourites (only when something is starred), Basic
//! (the shipped presets) and My Brushes (every other preset). Imported, bundle and user folders are recorded here.
//! User folders hold one level of subfolders. Deleting a folder is in `brush_library_delete`.

use crate::initial_brush;
use crate::preset_import::{ImportReport, ImportedTags, ResourceKind};
use crate::preset_store;
use crate::{preset_commands, resources};
use serde::{Deserialize, Serialize};
use sketch_core::brush::kpp::KppDocument;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

const LIBRARY_FILE_NAME: &str = "brush_library.json";
const BUNDLE_EXTENSION: &str = ".bundle";
const PRESET_EXTENSION: &str = ".kpp";
pub const IMPORTED_FOLDER_ID: &str = "imported";
const IMPORTED_FOLDER_NAME: &str = "Imported";
const BUNDLE_FOLDER_PREFIX: &str = "bundle-";
const USER_FOLDER_PREFIX: &str = "user-";
const DEFAULT_BUNDLE_NAME: &str = "Bundle";
const MAX_FOLDER_NAME_CHARS: usize = 40;
/// Name and file stem of a brush made with the header "+" button.
const NEW_BRUSH_NAME: &str = "New brush";
const NEW_BRUSH_STEM: &str = "new_brush";
/// Built-in folders that can be collapsed. They have no record in `folders`.
pub const BUILT_IN_FOLDER_IDS: [&str; 3] = ["favourites", "basic", "mine"];
/// Preset files the app seeds into an empty presets folder (see `resources.rs`).
pub const SHIPPED_PRESET_IDS: [&str; 4] = ["calligraphy_pen.kpp", "soft_airbrush.kpp", "studio_pen.kpp", "technical_pencil.kpp"];

/// Serialises every read-modify-write of the library file, so two commands cannot lose each other's change.
static LIBRARY_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderKind {
    Imported,
    Bundle,
    /// A folder the user made. It can be renamed and deleted, and may hold one level of subfolders.
    User,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryFolder {
    pub id: String,
    pub name: String,
    pub kind: FolderKind,
    /// The top-level user folder this subfolder sits in. Absent for top-level folders and for older files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Bundle folders only: the Krita tags of the bundle's presets, sorted. Each becomes a read-only subfolder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Bundle folders only: the tags of each preset in the bundle, by preset file name. Kept on re-import.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub brush_tags: BTreeMap<String, Vec<String>>,
}

/// A folder record with no tags. Tags are only ever set on bundle folders.
fn plain_folder(id: String, name: String, kind: FolderKind, parent: Option<String>) -> LibraryFolder {
    LibraryFolder { id, name, kind, parent, tags: Vec::new(), brush_tags: BTreeMap::new() }
}

/// The stored part of the library. Missing keys in the file mean empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LibraryState {
    /// Imported, bundle and user folders, in creation order. A subfolder comes after its parent.
    pub folders: Vec<LibraryFolder>,
    /// Preset file name to the id of the folder it is in.
    pub membership: BTreeMap<String, String>,
    pub favourites: BTreeSet<String>,
    /// Folder ids that are collapsed in the library.
    pub collapsed: BTreeSet<String>,
    /// Stabilizer the user set per brush, by preset id. Kept here, not in the `.kpp`, so imports stay byte-identical.
    pub stabilizers: BTreeMap<String, serde_json::Value>,
}

/// What the webview receives: the stored state plus the shipped preset names.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDto {
    #[serde(flatten)]
    pub state: LibraryState,
    pub shipped: Vec<String>,
}

fn library_path(root: &Path) -> PathBuf {
    root.join(LIBRARY_FILE_NAME)
}

/// Reads the stored state. A missing or unreadable file gives an empty state.
pub fn load(root: &Path) -> LibraryState {
    let Ok(text) = fs::read_to_string(library_path(root)) else {
        return LibraryState::default();
    };
    let mut state: LibraryState = serde_json::from_str(&text).unwrap_or_else(|error| {
        log::warn!("brush library file is unreadable, using an empty library: {error}");
        LibraryState::default()
    });
    drop_invalid_parents(&mut state);
    state
}

/// Drops a subfolder link that does not point at a top-level user folder (missing, cyclic or deeper than one
/// level). The folder then shows at the top level, so no brush is lost.
fn drop_invalid_parents(state: &mut LibraryState) {
    let before = state.folders.clone();
    let is_top_level_user = |id: &str| before.iter().any(|folder| folder.id == id && folder.kind == FolderKind::User && folder.parent.is_none());
    for folder in &mut state.folders {
        let Some(parent) = folder.parent.as_deref() else { continue };
        if folder.kind != FolderKind::User || parent == folder.id || !is_top_level_user(parent) {
            folder.parent = None;
        }
    }
}

/// Writes the state through a temp file, so a crash never leaves a half-written library file.
pub fn save(root: &Path, state: &LibraryState) -> io::Result<()> {
    fs::create_dir_all(root)?;
    let json = serde_json::to_string_pretty(state).map_err(io::Error::other)?;
    let path = library_path(root);
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, json).and_then(|()| fs::rename(&temp, &path)).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

fn lock() -> MutexGuard<'static, ()> {
    LIBRARY_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Loads, changes and saves the state under the lock. The change is not saved when `change` fails.
pub(crate) fn update(root: &Path, change: impl FnOnce(&mut LibraryState) -> Result<(), String>) -> Result<LibraryState, String> {
    let _guard = lock();
    let mut state = load(root);
    change(&mut state)?;
    save(root, &state).map_err(|error| error.to_string())?;
    Ok(state)
}

/// Adds `source_name` (the imported `.kpp` or `.bundle` file) to its folder: `Imported` for a single
/// preset, or a folder named after the bundle. Only the `added_presets` are placed. Nothing is
/// created when no preset was added.
pub fn assign_import(state: &mut LibraryState, source_name: &str, added_presets: &[String]) {
    if added_presets.is_empty() {
        return;
    }
    let lower = source_name.to_ascii_lowercase();
    let folder_id = if lower.ends_with(BUNDLE_EXTENSION) {
        bundle_folder_id(state, &source_name[..source_name.len() - BUNDLE_EXTENSION.len()])
    } else if lower.ends_with(PRESET_EXTENSION) {
        ensure_imported_folder(state);
        IMPORTED_FOLDER_ID.to_string()
    } else {
        return;
    };
    for preset_id in added_presets {
        state.membership.insert(preset_id.clone(), folder_id.clone());
    }
}

/// The next id with `prefix` and a number one above the highest already used (`bundle-1`, `bundle-2`, ...).
fn next_numbered_id(state: &LibraryState, prefix: &str) -> String {
    let next_number = state
        .folders
        .iter()
        .filter_map(|folder| folder.id.strip_prefix(prefix)?.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    format!("{prefix}{next_number}")
}

/// The name of the bundle folder for `source_name` (a `.bundle` file name): the file name without its extension,
/// or the default name when that is blank.
fn bundle_folder_name(source_name: &str) -> &str {
    let stem = &source_name[..source_name.len() - BUNDLE_EXTENSION.len()];
    if stem.trim().is_empty() {
        DEFAULT_BUNDLE_NAME
    } else {
        stem
    }
}

/// The id of the bundle folder named `name`, if there is one.
fn find_bundle_folder(state: &LibraryState, name: &str) -> Option<String> {
    state.folders.iter().find(|folder| folder.kind == FolderKind::Bundle && folder.name == name).map(|folder| folder.id.clone())
}

/// The id of the bundle folder named `name`, created when missing. The same bundle name reuses its folder.
fn bundle_folder_id(state: &mut LibraryState, name: &str) -> String {
    let name = if name.trim().is_empty() { DEFAULT_BUNDLE_NAME } else { name };
    if let Some(id) = find_bundle_folder(state, name) {
        return id;
    }
    let id = next_numbered_id(state, BUNDLE_FOLDER_PREFIX);
    state.folders.push(plain_folder(id.clone(), name.to_string(), FolderKind::Bundle, None));
    id
}

fn ensure_imported_folder(state: &mut LibraryState) {
    if !state.folders.iter().any(|folder| folder.id == IMPORTED_FOLDER_ID) {
        state.folders.push(plain_folder(IMPORTED_FOLDER_ID.to_string(), IMPORTED_FOLDER_NAME.to_string(), FolderKind::Imported, None));
    }
}

/// Stores the manifest tags of a bundle import on its folder. The folder's tag list is replaced, and each preset in
/// the import gets its tags (an empty list removes them). Membership is not changed, so brushes the user moved
/// stay where they are. Nothing is created unless `may_create` (some preset was newly added).
pub fn record_bundle_tags(state: &mut LibraryState, source_name: &str, tags: &ImportedTags, may_create: bool) {
    let name = bundle_folder_name(source_name);
    let folder_id = match find_bundle_folder(state, name) {
        Some(id) => id,
        None if may_create => bundle_folder_id(state, name),
        None => return,
    };
    let Some(folder) = state.folders.iter_mut().find(|folder| folder.id == folder_id) else {
        return;
    };
    folder.tags = tags.bundle_tags.clone();
    for (preset_id, preset_tags) in &tags.by_preset {
        if preset_tags.is_empty() {
            folder.brush_tags.remove(preset_id);
        } else {
            folder.brush_tags.insert(preset_id.clone(), preset_tags.clone());
        }
    }
}

/// The trimmed folder name, or an error. Names are shown as text only, but slashes, backslashes and control
/// characters are refused so a name can never be read as a path.
pub fn validate_folder_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("folder name is empty".to_string());
    }
    if trimmed.chars().count() > MAX_FOLDER_NAME_CHARS {
        return Err(format!("folder name is longer than {MAX_FOLDER_NAME_CHARS} characters"));
    }
    if trimmed.chars().any(|c| c.is_control() || c == '/' || c == '\\') {
        return Err("folder name has a character that is not allowed".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn is_user_folder(state: &LibraryState, folder_id: &str) -> bool {
    state.folders.iter().any(|folder| folder.id == folder_id && folder.kind == FolderKind::User)
}

fn is_top_level_user_folder(state: &LibraryState, folder_id: &str) -> bool {
    state.folders.iter().any(|folder| folder.id == folder_id && folder.kind == FolderKind::User && folder.parent.is_none())
}

/// Creates a user folder at the top level (`parent` None) or as a subfolder of a top-level user folder.
/// Returns the new id. A subfolder of a subfolder is refused: the library has one level of subfolders.
pub fn create_folder(state: &mut LibraryState, name: &str, parent: Option<&str>) -> Result<String, String> {
    let name = validate_folder_name(name)?;
    if let Some(parent_id) = parent {
        if !is_top_level_user_folder(state, parent_id) {
            return Err(format!("{parent_id:?} cannot hold a subfolder"));
        }
    }
    let id = next_numbered_id(state, USER_FOLDER_PREFIX);
    state.folders.push(plain_folder(id.clone(), name, FolderKind::User, parent.map(str::to_string)));
    Ok(id)
}

/// Renames a user folder. Imported and bundle folders keep their names.
pub fn rename_folder(state: &mut LibraryState, folder_id: &str, name: &str) -> Result<(), String> {
    let name = validate_folder_name(name)?;
    let folder = state
        .folders
        .iter_mut()
        .find(|folder| folder.id == folder_id && folder.kind == FolderKind::User)
        .ok_or_else(|| format!("{folder_id:?} cannot be renamed"))?;
    folder.name = name;
    Ok(())
}

/// Moves a brush into a user folder. The `.kpp` file stays where it is; only the stored membership changes.
pub fn move_brush(state: &mut LibraryState, preset_id: &str, folder_id: &str) -> Result<(), String> {
    if !is_user_folder(state, folder_id) {
        return Err(format!("{folder_id:?} is not a folder brushes can be moved into"));
    }
    state.membership.insert(preset_id.to_string(), folder_id.to_string());
    Ok(())
}

/// Writes a new brush made from the app's basic default (the launch brush, Studio Pen) and returns its id.
pub fn create_default_brush(presets_dir: &Path) -> Result<String, String> {
    let mut document = KppDocument::parse(initial_brush::STUDIO_PEN).map_err(|error| error.to_string())?;
    let mut settings = document.settings().map_err(|error| error.to_string())?;
    settings.name = NEW_BRUSH_NAME.to_string();
    document.apply(&settings).map_err(|error| error.to_string())?;
    preset_store::create(presets_dir, NEW_BRUSH_STEM, &document).map_err(|error| error.to_string())
}

/// The folder and its subfolders, in the order the library lists them.
pub fn folder_with_children(state: &LibraryState, folder_id: &str) -> Vec<LibraryFolder> {
    state.folders.iter().filter(|folder| folder.id == folder_id || folder.parent.as_deref() == Some(folder_id)).cloned().collect()
}

/// Drops the folder record and favourite of a preset that no longer exists.
pub fn forget_preset(state: &mut LibraryState, preset_id: &str) {
    state.membership.remove(preset_id);
    state.favourites.remove(preset_id);
    state.stabilizers.remove(preset_id);
}

/// Remembers the stabilizer of `preset_id`. The value is the webview's `StrokeSmoothingConfig`, stored as given.
pub fn set_stabilizer(state: &mut LibraryState, preset_id: &str, stabilizer: serde_json::Value) -> Result<(), String> {
    if !stabilizer.is_object() {
        return Err("stabilizer must be an object".to_string());
    }
    state.stabilizers.insert(preset_id.to_string(), stabilizer);
    Ok(())
}

/// Forgets the stabilizer of `preset_id`, so the brush falls back to the one in its file.
pub fn clear_stabilizer(state: &mut LibraryState, preset_id: &str) {
    state.stabilizers.remove(preset_id);
}

/// Sets whether `preset_id` is starred.
pub fn set_favourite(state: &mut LibraryState, preset_id: &str, favourite: bool) {
    if favourite {
        state.favourites.insert(preset_id.to_string());
    } else {
        state.favourites.remove(preset_id);
    }
}

/// Sets whether a folder is collapsed. Only built-in folders and existing folders are accepted.
pub fn set_collapsed(state: &mut LibraryState, folder_id: &str, collapsed: bool) -> Result<(), String> {
    let known = BUILT_IN_FOLDER_IDS.contains(&folder_id) || state.folders.iter().any(|folder| folder.id == folder_id);
    if !known {
        return Err(format!("unknown folder {folder_id:?}"));
    }
    if collapsed {
        state.collapsed.insert(folder_id.to_string());
    } else {
        state.collapsed.remove(folder_id);
    }
    Ok(())
}

/// Records a finished import in the library. Failures are logged, not returned: the files are already imported.
pub fn record_import(root: &Path, source_name: &str, report: &ImportReport) {
    let added: Vec<String> = report
        .added
        .iter()
        .filter(|file| file.kind == ResourceKind::Preset)
        .map(|file| file.file_name.clone())
        .collect();
    let is_bundle = source_name.to_ascii_lowercase().ends_with(BUNDLE_EXTENSION);
    if added.is_empty() && !is_bundle {
        return;
    }
    if let Err(error) = update(root, |state| {
        assign_import(state, source_name, &added);
        if is_bundle {
            record_bundle_tags(state, source_name, &report.tags, !added.is_empty());
        }
        Ok(())
    }) {
        log::warn!("could not record the import of {source_name} in the brush library: {error}");
    }
}

pub(crate) fn dto(state: LibraryState) -> LibraryDto {
    LibraryDto { state, shipped: SHIPPED_PRESET_IDS.iter().map(|id| id.to_string()).collect() }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewBrushDto {
    pub preset_id: String,
    pub library: LibraryDto,
}

#[tauri::command]
pub async fn rust_brush_library_state(app: tauri::AppHandle) -> Result<LibraryDto, String> {
    let root = resources::get_resources_root(&app);
    let _guard = lock();
    Ok(dto(load(&root)))
}

#[tauri::command]
pub async fn rust_brush_library_set_stabilizer(app: tauri::AppHandle, id: String, stabilizer: serde_json::Value) -> Result<LibraryDto, String> {
    preset_store::validate_id(&id).map_err(|error| error.to_string())?;
    let root = resources::get_resources_root(&app);
    update(&root, |state| set_stabilizer(state, &id, stabilizer)).map(dto)
}

#[tauri::command]
pub async fn rust_brush_library_clear_stabilizer(app: tauri::AppHandle, id: String) -> Result<LibraryDto, String> {
    preset_store::validate_id(&id).map_err(|error| error.to_string())?;
    let root = resources::get_resources_root(&app);
    update(&root, |state| {
        clear_stabilizer(state, &id);
        Ok(())
    })
    .map(dto)
}

#[tauri::command]
pub async fn rust_brush_library_set_favourite(app: tauri::AppHandle, id: String, favourite: bool) -> Result<LibraryDto, String> {
    preset_store::validate_id(&id).map_err(|error| error.to_string())?;
    let root = resources::get_resources_root(&app);
    update(&root, |state| {
        set_favourite(state, &id, favourite);
        Ok(())
    })
    .map(dto)
}

#[tauri::command]
pub async fn rust_brush_library_set_collapsed(app: tauri::AppHandle, folder_id: String, collapsed: bool) -> Result<LibraryDto, String> {
    let root = resources::get_resources_root(&app);
    update(&root, |state| set_collapsed(state, &folder_id, collapsed)).map(dto)
}

#[tauri::command]
pub async fn rust_brush_library_create_folder(app: tauri::AppHandle, name: String, parent_id: Option<String>) -> Result<LibraryDto, String> {
    let root = resources::get_resources_root(&app);
    update(&root, |state| create_folder(state, &name, parent_id.as_deref()).map(|_| ())).map(dto)
}

#[tauri::command]
pub async fn rust_brush_library_rename_folder(app: tauri::AppHandle, folder_id: String, name: String) -> Result<LibraryDto, String> {
    let root = resources::get_resources_root(&app);
    update(&root, |state| rename_folder(state, &folder_id, &name)).map(dto)
}

#[tauri::command]
pub async fn rust_brush_library_move_brush(app: tauri::AppHandle, id: String, folder_id: String) -> Result<LibraryDto, String> {
    preset_store::validate_id(&id).map_err(|error| error.to_string())?;
    let root = resources::get_resources_root(&app);
    update(&root, |state| move_brush(state, &id, &folder_id)).map(dto)
}

/// Makes a brush from the default and places it in `folder_id` (None: My Brushes).
#[tauri::command]
pub async fn rust_brush_library_new_brush(app: tauri::AppHandle, folder_id: Option<String>) -> Result<NewBrushDto, String> {
    let (presets_dir, _) = preset_commands::preset_dirs(&app)?;
    let root = resources::get_resources_root(&app);
    if let Some(folder) = folder_id.as_deref() {
        if !is_user_folder(&load(&root), folder) {
            return Err(format!("{folder:?} is not a folder brushes can be moved into"));
        }
    }
    let preset_id = create_default_brush(&presets_dir)?;
    let library = match folder_id {
        Some(folder) => update(&root, |state| move_brush(state, &preset_id, &folder)).unwrap_or_else(|error| {
            log::warn!("new brush {preset_id} was made but not placed in its folder: {error}");
            load(&root)
        }),
        None => load(&root),
    };
    Ok(NewBrushDto { preset_id, library: dto(library) })
}

/// Clears the record of a preset that was deleted. Called after `rust_preset_delete`.
pub fn forget_deleted_preset(root: &Path, preset_id: &str) {
    if let Err(error) = update(root, |state| {
        forget_preset(state, preset_id);
        Ok(())
    }) {
        log::warn!("could not update the brush library after deleting {preset_id}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset_import::ImportedFile;
    use crate::preset_store::test_support::TestDir;

    fn added(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn preset_file(name: &str) -> ImportedFile {
        ImportedFile { kind: ResourceKind::Preset, file_name: name.to_string() }
    }

    fn bundle_state() -> LibraryState {
        let mut state = LibraryState::default();
        assign_import(&mut state, "Ink Pack.bundle", &added(&["Ink.kpp", "Pen.kpp"]));
        state
    }

    #[test]
    fn single_preset_import_goes_to_one_imported_folder() {
        let mut state = LibraryState::default();
        assign_import(&mut state, "Ink.kpp", &added(&["Ink.kpp"]));
        assign_import(&mut state, "Pen.KPP", &added(&["Pen.kpp"]));
        assert_eq!(state.folders, vec![plain_folder("imported".into(), "Imported".into(), FolderKind::Imported, None)]);
        assert_eq!(state.membership.get("Ink.kpp").map(String::as_str), Some("imported"));
        assert_eq!(state.membership.get("Pen.kpp").map(String::as_str), Some("imported"));
    }

    #[test]
    fn bundle_import_makes_a_folder_named_after_the_bundle() {
        let state = bundle_state();
        assert_eq!(state.folders, vec![plain_folder("bundle-1".into(), "Ink Pack".into(), FolderKind::Bundle, None)]);
    }

    #[test]
    fn the_same_bundle_name_reuses_its_folder_and_a_new_name_gets_a_new_one() {
        let mut state = bundle_state();
        assign_import(&mut state, "Ink Pack.BUNDLE", &added(&["Ink-1.kpp"]));
        assign_import(&mut state, "Other.bundle", &added(&["Other.kpp"]));
        let names: Vec<&str> = state.folders.iter().map(|folder| folder.name.as_str()).collect();
        assert_eq!(names, ["Ink Pack", "Other"]);
        assert_eq!(state.membership.get("Ink-1.kpp").map(String::as_str), Some("bundle-1"));
        assert_eq!(state.membership.get("Other.kpp").map(String::as_str), Some("bundle-2"));
    }

    #[test]
    fn nothing_is_recorded_when_no_preset_was_added_or_the_file_is_not_a_brush_file() {
        let mut state = LibraryState::default();
        assign_import(&mut state, "Empty.bundle", &[]);
        assign_import(&mut state, "chalk.abr", &added(&["chalk.kpp"]));
        assert_eq!(state, LibraryState::default());
    }

    #[test]
    fn a_bundle_with_no_name_gets_a_default_folder_name() {
        let mut state = LibraryState::default();
        assign_import(&mut state, ".bundle", &added(&["A.kpp"]));
        assert_eq!(state.folders[0].name, "Bundle");
    }

    #[test]
    fn favourites_toggle_and_forgetting_a_preset_drops_its_record() {
        let mut state = bundle_state();
        set_favourite(&mut state, "Ink.kpp", true);
        set_favourite(&mut state, "Pen.kpp", true);
        set_favourite(&mut state, "Pen.kpp", false);
        assert_eq!(state.favourites.iter().collect::<Vec<_>>(), [&"Ink.kpp".to_string()]);
        forget_preset(&mut state, "Ink.kpp");
        assert!(state.favourites.is_empty());
        assert!(!state.membership.contains_key("Ink.kpp"));
        assert!(state.membership.contains_key("Pen.kpp"));
    }

    #[test]
    fn collapse_accepts_built_in_and_existing_folders_only() {
        let mut state = bundle_state();
        assert!(set_collapsed(&mut state, "basic", true).is_ok());
        assert!(set_collapsed(&mut state, "bundle-1", true).is_ok());
        assert!(set_collapsed(&mut state, "nope", true).is_err());
        assert!(state.collapsed.contains("basic"));
        set_collapsed(&mut state, "basic", false).unwrap();
        assert!(!state.collapsed.contains("basic"));
    }

    #[test]
    fn record_import_stores_only_added_presets_and_ignores_skipped_ones() {
        let dir = TestDir::new("record_import");
        let report = ImportReport {
            added: vec![preset_file("Ink.kpp"), ImportedFile { kind: ResourceKind::Brush, file_name: "tip.gbr".into() }],
            skipped: vec![preset_file("Old.kpp")],
            warnings: Vec::new(),
            tags: ImportedTags::default(),
        };
        record_import(dir.path(), "Set.bundle", &report);
        let stored = load(dir.path());
        assert_eq!(stored.membership.keys().collect::<Vec<_>>(), [&"Ink.kpp".to_string()]);
        assert_eq!(stored.folders[0].name, "Set");
    }

    #[test]
    fn a_missing_or_corrupt_library_file_loads_as_empty() {
        let dir = TestDir::new("load_empty");
        assert_eq!(load(dir.path()), LibraryState::default());
        fs::write(library_path(dir.path()), b"{ not json").unwrap();
        assert_eq!(load(dir.path()), LibraryState::default());
    }

    #[test]
    fn stabilizer_is_remembered_per_preset_and_dropped_with_the_preset() {
        let mut state = LibraryState::default();
        set_stabilizer(&mut state, "Ink.kpp", serde_json::json!({ "mode": "movingAverage" })).unwrap();
        set_stabilizer(&mut state, "Pen.kpp", serde_json::json!({ "mode": "none" })).unwrap();
        assert_eq!(state.stabilizers["Ink.kpp"]["mode"], "movingAverage");
        forget_preset(&mut state, "Ink.kpp");
        assert!(!state.stabilizers.contains_key("Ink.kpp"));
        assert!(state.stabilizers.contains_key("Pen.kpp"));
    }

    #[test]
    fn stabilizer_rejects_non_object_values_and_keeps_the_old_one() {
        let mut state = LibraryState::default();
        set_stabilizer(&mut state, "Ink.kpp", serde_json::json!({ "mode": "none" })).unwrap();
        assert!(set_stabilizer(&mut state, "Ink.kpp", serde_json::json!(null)).is_err());
        assert!(set_stabilizer(&mut state, "Ink.kpp", serde_json::json!(3)).is_err());
        assert_eq!(state.stabilizers["Ink.kpp"]["mode"], "none");
    }

    #[test]
    fn clearing_a_stabilizer_forgets_only_that_brush() {
        let mut state = LibraryState::default();
        set_stabilizer(&mut state, "Ink.kpp", serde_json::json!({ "mode": "streamline" })).unwrap();
        set_stabilizer(&mut state, "Pen.kpp", serde_json::json!({ "mode": "none" })).unwrap();
        clear_stabilizer(&mut state, "Ink.kpp");
        clear_stabilizer(&mut state, "Missing.kpp");
        assert!(!state.stabilizers.contains_key("Ink.kpp"));
        assert!(state.stabilizers.contains_key("Pen.kpp"));
    }

    #[test]
    fn saved_state_round_trips_through_the_file() {
        let dir = TestDir::new("round_trip");
        let mut state = bundle_state();
        set_favourite(&mut state, "Ink.kpp", true);
        set_collapsed(&mut state, "mine", true).unwrap();
        save(dir.path(), &state).unwrap();
        assert!(!dir.path().join("brush_library.json.tmp").exists());
        assert_eq!(load(dir.path()), state);
    }

    #[test]
    fn update_does_not_save_when_the_change_fails() {
        let dir = TestDir::new("update_fail");
        let result = update(dir.path(), |state| set_collapsed(state, "nope", true));
        assert!(result.is_err());
        assert!(!library_path(dir.path()).exists());
    }

    #[test]
    fn dto_lists_the_shipped_presets() {
        let value = serde_json::to_value(dto(bundle_state())).unwrap();
        assert_eq!(value["folders"][0]["kind"], "bundle");
        assert_eq!(value["membership"]["Ink.kpp"], "bundle-1");
        assert_eq!(value["shipped"].as_array().unwrap().len(), SHIPPED_PRESET_IDS.len());
    }

    fn user_state() -> LibraryState {
        let mut state = LibraryState::default();
        create_folder(&mut state, "Inks", None).unwrap();
        create_folder(&mut state, "Sub", Some("user-1")).unwrap();
        state
    }

    #[test]
    fn folder_names_are_trimmed_and_checked() {
        assert_eq!(validate_folder_name("  Inks  ").unwrap(), "Inks");
        assert!(validate_folder_name("   ").is_err());
        assert!(validate_folder_name("").is_err());
        assert!(validate_folder_name("a/b").is_err());
        assert!(validate_folder_name("a\\b").is_err());
        assert!(validate_folder_name("tab\tname").is_err());
        assert!(validate_folder_name(&"x".repeat(MAX_FOLDER_NAME_CHARS + 1)).is_err());
        assert!(validate_folder_name(&"x".repeat(MAX_FOLDER_NAME_CHARS)).is_ok());
    }

    #[test]
    fn user_folders_nest_one_level_only() {
        let mut state = user_state();
        assert_eq!(state.folders[1].parent.as_deref(), Some("user-1"));
        assert!(create_folder(&mut state, "Deeper", Some("user-2")).is_err());
        assert!(create_folder(&mut state, "Nope", Some("missing")).is_err());
        assert!(create_folder(&mut state, "Nope", Some("imported")).is_err());
        assert_eq!(state.folders.len(), 2);
    }

    #[test]
    fn a_subfolder_cannot_go_under_a_bundle() {
        let mut state = bundle_state();
        assert!(create_folder(&mut state, "Sub", Some("bundle-1")).is_err());
    }

    #[test]
    fn only_user_folders_can_be_renamed() {
        let mut state = user_state();
        rename_folder(&mut state, "user-2", "Renamed").unwrap();
        assert_eq!(state.folders[1].name, "Renamed");
        assert!(rename_folder(&mut state, "user-1", "").is_err());
        assert_eq!(state.folders[0].name, "Inks");
        let mut bundles = bundle_state();
        assert!(rename_folder(&mut bundles, "bundle-1", "New").is_err());
        assert!(rename_folder(&mut bundles, "basic", "New").is_err());
    }

    #[test]
    fn a_brush_moves_only_into_a_user_folder() {
        let mut state = user_state();
        move_brush(&mut state, "Ink.kpp", "user-2").unwrap();
        assert_eq!(state.membership.get("Ink.kpp").map(String::as_str), Some("user-2"));
        assert!(move_brush(&mut state, "Ink.kpp", "basic").is_err());
        assert!(move_brush(&mut state, "Ink.kpp", "missing").is_err());
        assert_eq!(state.membership.get("Ink.kpp").map(String::as_str), Some("user-2"));
    }

    #[test]
    fn a_subfolder_link_that_is_invalid_on_load_becomes_top_level() {
        let dir = TestDir::new("drop_parents");
        let text = serde_json::json!({
            "folders": [
                { "id": "user-1", "name": "Loop A", "kind": "user", "parent": "user-2" },
                { "id": "user-2", "name": "Loop B", "kind": "user", "parent": "user-1" },
                { "id": "user-3", "name": "Self", "kind": "user", "parent": "user-3" },
                { "id": "user-4", "name": "Gone", "kind": "user", "parent": "user-9" },
                { "id": "imported", "name": "Imported", "kind": "imported", "parent": "user-1" },
            ]
        });
        fs::write(library_path(dir.path()), text.to_string()).unwrap();
        let loaded = load(dir.path());
        assert!(loaded.folders.iter().all(|folder| folder.parent.is_none()));
        assert_eq!(loaded.folders.len(), 5);
    }

    #[test]
    fn a_valid_subfolder_link_survives_load() {
        let dir = TestDir::new("keep_parent");
        save(dir.path(), &user_state()).unwrap();
        assert_eq!(load(dir.path()).folders[1].parent.as_deref(), Some("user-1"));
    }

    #[test]
    fn older_library_files_without_a_parent_still_load() {
        let dir = TestDir::new("old_file");
        let text = r#"{"folders":[{"id":"bundle-1","name":"Ink","kind":"bundle"}],"membership":{"Ink.kpp":"bundle-1"}}"#;
        fs::write(library_path(dir.path()), text).unwrap();
        let loaded = load(dir.path());
        assert_eq!(loaded.folders[0].parent, None);
        assert_eq!(loaded.membership["Ink.kpp"], "bundle-1");
    }

    #[test]
    fn a_new_brush_is_written_from_the_default_and_named_new_brush() {
        let dir = TestDir::new("new_brush");
        let presets = dir.path().join("presets");
        let first = create_default_brush(&presets).unwrap();
        let second = create_default_brush(&presets).unwrap();
        assert_eq!(first, "new_brush.kpp");
        assert_eq!(second, "new_brush-1.kpp");
        let document = preset_store::load(&presets, &first).unwrap();
        assert_eq!(document.settings().unwrap().name, "New brush");
    }

    fn tagged(entries: &[(&str, &[&str])], bundle_tags: &[&str]) -> ImportedTags {
        ImportedTags {
            bundle_tags: bundle_tags.iter().map(|tag| tag.to_string()).collect(),
            by_preset: entries.iter().map(|(file, tags)| (file.to_string(), tags.iter().map(|tag| tag.to_string()).collect())).collect(),
        }
    }

    #[test]
    fn bundle_tags_are_stored_on_the_bundle_folder_with_each_brush_tags() {
        let mut state = bundle_state();
        let tags = tagged(&[("Ink.kpp", &["SK2", "Ink"]), ("Pen.kpp", &[])], &["Ink", "SK2"]);
        record_bundle_tags(&mut state, "Ink Pack.bundle", &tags, false);
        let folder = &state.folders[0];
        assert_eq!(folder.tags, ["Ink", "SK2"]);
        assert_eq!(folder.brush_tags.len(), 1);
        assert_eq!(folder.brush_tags["Ink.kpp"], ["SK2", "Ink"]);
    }

    #[test]
    fn reimporting_a_bundle_adds_tags_without_moving_brushes_or_touching_favourites() {
        let dir = TestDir::new("bundle_reimport");
        let mut state = bundle_state();
        set_favourite(&mut state, "Ink.kpp", true);
        state.folders.push(plain_folder("user-1".into(), "Mine".into(), FolderKind::User, None));
        move_brush(&mut state, "Ink.kpp", "user-1").unwrap();
        save(dir.path(), &state).unwrap();

        let report = ImportReport {
            skipped: vec![preset_file("Ink.kpp"), preset_file("Pen.kpp")],
            tags: tagged(&[("Ink.kpp", &["SK2"]), ("Pen.kpp", &["SK2"])], &["SK2"]),
            ..Default::default()
        };
        record_import(dir.path(), "Ink Pack.bundle", &report);

        let stored = load(dir.path());
        assert_eq!(stored.folders.len(), 2, "no second bundle folder");
        assert_eq!(stored.membership["Ink.kpp"], "user-1");
        assert_eq!(stored.membership["Pen.kpp"], "bundle-1");
        assert!(stored.favourites.contains("Ink.kpp"));
        assert_eq!(stored.folders[0].tags, ["SK2"]);
        assert_eq!(stored.folders[0].brush_tags["Pen.kpp"], ["SK2"]);
    }

    #[test]
    fn a_skipped_only_import_creates_no_folder_but_updates_an_existing_one() {
        let mut state = LibraryState::default();
        let tags = tagged(&[("Ink.kpp", &["SK2"])], &["SK2"]);
        record_bundle_tags(&mut state, "Gone.bundle", &tags, false);
        assert!(state.folders.is_empty());

        let mut state = bundle_state();
        record_bundle_tags(&mut state, "Ink Pack.bundle", &tags, false);
        assert_eq!(state.folders.len(), 1);
        assert_eq!(state.folders[0].tags, ["SK2"]);
    }

    #[test]
    fn a_reimport_with_fewer_tags_replaces_the_old_ones_and_empty_lists_drop_a_brush() {
        let mut state = bundle_state();
        record_bundle_tags(&mut state, "Ink Pack.bundle", &tagged(&[("Ink.kpp", &["Old"])], &["Old"]), false);
        record_bundle_tags(&mut state, "Ink Pack.bundle", &tagged(&[("Ink.kpp", &[])], &["New"]), false);
        assert_eq!(state.folders[0].tags, ["New"]);
        assert!(state.folders[0].brush_tags.is_empty());
    }

    #[test]
    fn tags_survive_a_save_and_load_and_empty_tags_are_not_written() {
        let dir = TestDir::new("bundle_tags_file");
        let mut state = bundle_state();
        record_bundle_tags(&mut state, "Ink Pack.bundle", &tagged(&[("Ink.kpp", &["SK2"])], &["SK2"]), true);
        save(dir.path(), &state).unwrap();
        assert_eq!(load(dir.path()), state);

        let plain = dir.path().join("plain.json");
        fs::write(&plain, serde_json::to_string(&LibraryState::default()).unwrap()).unwrap();
        let text = fs::read_to_string(&plain).unwrap();
        assert!(!text.contains("tags"), "{text}");
    }

    #[test]
    fn a_library_file_from_before_bundle_tags_loads_with_no_tags() {
        let text = r#"{"folders":[{"id":"bundle-1","name":"Ink","kind":"bundle"}],"membership":{"Ink.kpp":"bundle-1"}}"#;
        let loaded: LibraryState = serde_json::from_str(text).unwrap();
        assert!(loaded.folders[0].tags.is_empty());
        assert!(loaded.folders[0].brush_tags.is_empty());
    }
}

/// A bundle imported before tags were stored, then imported again with its manifest, and a delete in between.
#[cfg(test)]
mod bundle_reimport_tests {
    use super::*;
    use crate::brush_library_delete::delete_folders;
    use crate::preset_import::{import_file, ImportTargets};
    use crate::preset_store::test_support::{sample, TestDir};
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    /// The folders the importer writes to, as in `preset_import.rs`.
    const PRESET_FOLDER: &str = "paintoppresets";
    const BRUSH_FOLDER: &str = "brushes";
    const PATTERN_FOLDER: &str = "patterns";

    const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">
 <manifest:file-entry manifest:media-type="application/x-krita-resourcebundle" manifest:full-path="/"/>
 <manifest:file-entry manifest:media-type="paintoppresets" manifest:full-path="paintoppresets/Ink.kpp"><manifest:tags><manifest:tag>Ink</manifest:tag></manifest:tags></manifest:file-entry>
 <manifest:file-entry manifest:media-type="paintoppresets" manifest:full-path="paintoppresets/Pen.kpp"><manifest:tags><manifest:tag>Ink</manifest:tag><manifest:tag>Pen</manifest:tag></manifest:tags></manifest:file-entry>
</manifest:manifest>"#;

    /// A real-shaped `.bundle` zip: `META-INF/manifest.xml` (optional) plus two presets.
    fn bundle_file(dir: &Path, with_manifest: bool) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let mut entries: Vec<(&str, Vec<u8>)> = vec![("paintoppresets/Ink.kpp", sample()), ("paintoppresets/Pen.kpp", sample())];
        if with_manifest {
            entries.push(("META-INF/manifest.xml", MANIFEST.as_bytes().to_vec()));
        }
        for (name, bytes) in &entries {
            writer.start_file(*name, SimpleFileOptions::default()).unwrap();
            writer.write_all(bytes).unwrap();
        }
        let path = dir.join("Ink Set.bundle");
        fs::write(&path, writer.finish().unwrap().into_inner()).unwrap();
        path
    }

    /// Imports the bundle the way the app does and records it. Returns the report for assertions.
    fn import(root: &TestDir, source: &Path, presets: &Path) -> ImportReport {
        let brushes = root.path().join(BRUSH_FOLDER);
        let patterns = root.path().join(PATTERN_FOLDER);
        for dir in [presets, brushes.as_path(), patterns.as_path()] {
            fs::create_dir_all(dir).unwrap();
        }
        let targets = ImportTargets { presets, brushes: &brushes, patterns: &patterns };
        let report = import_file(source, targets).unwrap();
        let name = source.file_name().unwrap().to_string_lossy().into_owned();
        record_import(root.path(), &name, &report);
        report
    }

    fn bundle_folders(state: &LibraryState) -> Vec<&LibraryFolder> {
        state.folders.iter().filter(|folder| folder.kind == FolderKind::Bundle).collect()
    }

    #[test]
    fn reimporting_a_bundle_from_before_tags_adds_tags_without_duplicates() {
        let root = TestDir::new("bundle_reimport_tags");
        let presets = root.path().join(PRESET_FOLDER);
        let old_file = bundle_file(&root.path().join("before"), false);
        let new_file = bundle_file(&root.path().join("after"), true);

        import(&root, &old_file, &presets);
        let before = load(root.path());
        assert_eq!(bundle_folders(&before).len(), 1);
        assert!(before.folders[0].tags.is_empty());

        let report = import(&root, &new_file, &presets);
        assert!(report.added.is_empty(), "identical presets must not be added again");
        let after = load(root.path());
        assert_eq!(bundle_folders(&after).len(), 1, "no second bundle folder");
        assert_eq!(after.folders.len(), 1);
        let folder = &after.folders[0];
        assert_eq!(folder.id, before.folders[0].id);
        assert_eq!(folder.tags, ["Ink", "Pen"]);
        assert_eq!(folder.brush_tags["Ink.kpp"], ["Ink"]);
        assert_eq!(folder.brush_tags["Pen.kpp"], ["Ink", "Pen"]);
        assert_eq!(after.membership["Ink.kpp"], folder.id);
        assert_eq!(after.membership["Pen.kpp"], folder.id);

        // A third import changes nothing.
        import(&root, &new_file, &presets);
        assert_eq!(load(root.path()), after);
    }

    #[test]
    fn a_deleted_bundle_can_be_imported_again_and_gets_its_tags() {
        let root = TestDir::new("bundle_delete_reimport");
        let presets = root.path().join(PRESET_FOLDER);
        let bundle = bundle_file(&root.path().join("source"), true);
        import(&root, &bundle, &presets);
        let bundle_id = load(root.path()).folders[0].id.clone();

        update(root.path(), |state| delete_folders(state, &presets, &bundle_id, "2024-05-01", 1_714_521_600).map(|_| ())).unwrap();
        let deleted = load(root.path());
        assert!(bundle_folders(&deleted).is_empty());
        assert!(deleted.membership.is_empty());
        assert!(!presets.join("Ink.kpp").exists(), "brush files left the presets folder");

        let report = import(&root, &bundle, &presets);
        assert_eq!(report.added.len(), 2, "the deleted presets are imported again");
        let again = load(root.path());
        assert_eq!(bundle_folders(&again).len(), 1);
        let folder = &again.folders[0];
        assert_eq!(folder.tags, ["Ink", "Pen"]);
        assert_eq!(folder.brush_tags["Pen.kpp"], ["Ink", "Pen"]);
        assert_eq!(again.membership["Pen.kpp"], folder.id);
    }
}
