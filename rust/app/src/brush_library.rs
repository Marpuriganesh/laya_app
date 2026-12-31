//! Brush library folders, favourites and collapse state, kept in `brush_library.json` beside the
//! resources folders. The `.kpp` files are never changed: folder membership is stored here, by file name.
//!
//! Folders the library shows without a record: Favourites (only when something is starred), Basic
//! (the shipped presets) and My Brushes (every other preset). Imported folders are recorded here.

use crate::preset_import::{ImportReport, ResourceKind};
use crate::preset_store::{self, PresetError};
use crate::{preset_commands, resources};
use serde::{Deserialize, Serialize};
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
const DEFAULT_BUNDLE_NAME: &str = "Bundle";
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryFolder {
    pub id: String,
    pub name: String,
    pub kind: FolderKind,
}

/// The stored part of the library. Missing keys in the file mean empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LibraryState {
    /// Imported folders, in creation order.
    pub folders: Vec<LibraryFolder>,
    /// Preset file name to the id of its imported folder.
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
    serde_json::from_str(&text).unwrap_or_else(|error| {
        log::warn!("brush library file is unreadable, using an empty library: {error}");
        LibraryState::default()
    })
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
fn update(root: &Path, change: impl FnOnce(&mut LibraryState) -> Result<(), String>) -> Result<LibraryState, String> {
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

/// The id of the bundle folder named `name`, created when missing. The same bundle name reuses its folder.
fn bundle_folder_id(state: &mut LibraryState, name: &str) -> String {
    let name = if name.trim().is_empty() { DEFAULT_BUNDLE_NAME } else { name };
    if let Some(folder) = state.folders.iter().find(|folder| folder.kind == FolderKind::Bundle && folder.name == name) {
        return folder.id.clone();
    }
    let next_number = state
        .folders
        .iter()
        .filter_map(|folder| folder.id.strip_prefix(BUNDLE_FOLDER_PREFIX)?.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    let id = format!("{BUNDLE_FOLDER_PREFIX}{next_number}");
    state.folders.push(LibraryFolder { id: id.clone(), name: name.to_string(), kind: FolderKind::Bundle });
    id
}

fn ensure_imported_folder(state: &mut LibraryState) {
    if !state.folders.iter().any(|folder| folder.id == IMPORTED_FOLDER_ID) {
        state.folders.push(LibraryFolder {
            id: IMPORTED_FOLDER_ID.to_string(),
            name: IMPORTED_FOLDER_NAME.to_string(),
            kind: FolderKind::Imported,
        });
    }
}

/// The preset names in bundle folder `folder_id`, sorted. `None` when the folder is not a bundle.
pub fn bundle_members(state: &LibraryState, folder_id: &str) -> Option<Vec<String>> {
    let is_bundle = state.folders.iter().any(|folder| folder.id == folder_id && folder.kind == FolderKind::Bundle);
    if !is_bundle {
        return None;
    }
    Some(state.membership.iter().filter(|(_, folder)| folder.as_str() == folder_id).map(|(id, _)| id.clone()).collect())
}

/// Deletes the bundle folder's presets (moved to `.deleted/`, as every delete is), then removes the folder
/// and its records. A preset file that is already gone is not an error. Other errors stop the removal and
/// leave the state as it was.
pub fn remove_bundle_with(state: &mut LibraryState, presets_dir: &Path, folder_id: &str) -> Result<(), String> {
    let members = bundle_members(state, folder_id).ok_or_else(|| format!("{folder_id:?} is not a bundle folder"))?;
    for preset_id in &members {
        match preset_store::delete(presets_dir, preset_id) {
            Ok(()) => {}
            Err(PresetError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    for preset_id in &members {
        forget_preset(state, preset_id);
    }
    state.folders.retain(|folder| folder.id != folder_id);
    state.collapsed.remove(folder_id);
    Ok(())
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

/// Sets whether a folder is collapsed. Only built-in folders and existing imported folders are accepted.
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
    if added.is_empty() {
        return;
    }
    if let Err(error) = update(root, |state| {
        assign_import(state, source_name, &added);
        Ok(())
    }) {
        log::warn!("could not record the import of {source_name} in the brush library: {error}");
    }
}

fn dto(state: LibraryState) -> LibraryDto {
    LibraryDto { state, shipped: SHIPPED_PRESET_IDS.iter().map(|id| id.to_string()).collect() }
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

/// Removes a bundle folder and moves its presets to `.deleted/`.
#[tauri::command]
pub async fn rust_brush_library_remove_bundle(app: tauri::AppHandle, folder_id: String) -> Result<LibraryDto, String> {
    let (presets_dir, _) = preset_commands::preset_dirs(&app)?;
    let root = resources::get_resources_root(&app);
    update(&root, |state| remove_bundle_with(state, &presets_dir, &folder_id)).map(dto)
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
    use crate::preset_store::test_support::{sample, TestDir};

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
        assert_eq!(state.folders, vec![LibraryFolder { id: "imported".into(), name: "Imported".into(), kind: FolderKind::Imported }]);
        assert_eq!(state.membership.get("Ink.kpp").map(String::as_str), Some("imported"));
        assert_eq!(state.membership.get("Pen.kpp").map(String::as_str), Some("imported"));
    }

    #[test]
    fn bundle_import_makes_a_folder_named_after_the_bundle() {
        let state = bundle_state();
        assert_eq!(state.folders, vec![LibraryFolder { id: "bundle-1".into(), name: "Ink Pack".into(), kind: FolderKind::Bundle }]);
        assert_eq!(bundle_members(&state, "bundle-1"), Some(added(&["Ink.kpp", "Pen.kpp"])));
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
    fn bundle_members_is_none_for_imported_and_unknown_folders() {
        let mut state = bundle_state();
        assign_import(&mut state, "Ink.kpp", &added(&["Solo.kpp"]));
        assert_eq!(bundle_members(&state, "imported"), None);
        assert_eq!(bundle_members(&state, "missing"), None);
        assert_eq!(bundle_members(&state, "basic"), None);
    }

    #[test]
    fn removing_a_bundle_deletes_its_files_into_deleted_and_keeps_other_folders() {
        let dir = TestDir::new("remove_bundle");
        let presets = dir.path().join("presets");
        fs::create_dir_all(&presets).unwrap();
        fs::write(presets.join("Ink.kpp"), sample()).unwrap();
        fs::write(presets.join("Pen.kpp"), sample()).unwrap();
        fs::write(presets.join("Solo.kpp"), sample()).unwrap();
        let mut state = bundle_state();
        assign_import(&mut state, "Solo.kpp", &added(&["Solo.kpp"]));
        set_favourite(&mut state, "Ink.kpp", true);
        set_collapsed(&mut state, "bundle-1", true).unwrap();

        remove_bundle_with(&mut state, &presets, "bundle-1").unwrap();

        assert!(!presets.join("Ink.kpp").exists());
        assert!(!presets.join("Pen.kpp").exists());
        assert_eq!(fs::read(presets.join(".deleted").join("Ink.kpp")).unwrap(), sample());
        assert!(presets.join("Solo.kpp").exists());
        assert_eq!(state.folders.len(), 1);
        assert_eq!(state.folders[0].id, "imported");
        assert!(state.favourites.is_empty());
        assert!(state.collapsed.is_empty());
        assert!(!state.membership.contains_key("Ink.kpp"));
    }

    #[test]
    fn removing_a_bundle_whose_files_are_already_gone_still_removes_the_folder() {
        let dir = TestDir::new("remove_missing");
        let presets = dir.path().join("presets");
        fs::create_dir_all(&presets).unwrap();
        let mut state = bundle_state();
        remove_bundle_with(&mut state, &presets, "bundle-1").unwrap();
        assert!(state.folders.is_empty());
        assert!(state.membership.is_empty());
    }

    #[test]
    fn removing_a_non_bundle_folder_changes_nothing() {
        let dir = TestDir::new("remove_imported");
        let mut state = LibraryState::default();
        assign_import(&mut state, "Ink.kpp", &added(&["Ink.kpp"]));
        let before = state.clone();
        assert!(remove_bundle_with(&mut state, dir.path(), "imported").is_err());
        assert_eq!(state, before);
    }

    #[test]
    fn a_failed_delete_stops_the_removal_and_keeps_the_folder() {
        let dir = TestDir::new("remove_fail");
        let presets = dir.path().join("presets");
        fs::create_dir_all(&presets).unwrap();
        fs::write(presets.join("Ink.kpp"), sample()).unwrap();
        // A file where `.deleted/` should be makes the delete fail before anything moves.
        fs::write(presets.join(".deleted"), b"not a folder").unwrap();
        let mut state = bundle_state();
        assert!(remove_bundle_with(&mut state, &presets, "bundle-1").is_err());
        assert!(presets.join("Ink.kpp").exists());
        assert_eq!(state.folders.len(), 1);
        assert_eq!(state.membership.get("Ink.kpp").map(String::as_str), Some("bundle-1"));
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
}
