//! Deleting brush folders and bundles into "Recently deleted", and restoring them. Nothing is ever destroyed by the app.
//!
//! A deleted folder's brush files move into `.deleted/<folder>-<date>/`, one new folder per deletion, never overwriting
//! an earlier one. The folder also gets `deleted.json`, which records the folder, its brushes, favourites, stabilizers
//! and collapse state, so the entry survives a restart. Restoring moves the files back and puts the records back.
//! Files are only ever moved, never unlinked.

use crate::brush_library::{dto, folder_with_children, forget_preset, update, FolderKind, LibraryDto, LibraryFolder, LibraryState};
use crate::preset_store::{self, PresetError, DELETED_DIR};
use crate::{preset_commands, resources};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const META_FILE: &str = "deleted.json";
const SECS_PER_DAY: u64 = 86_400;

/// What one deletion removed. Stored as `deleted.json` in its folder under `.deleted/`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Deletion {
    pub label: String,
    /// Unix seconds when the folder was deleted.
    pub deleted_at: u64,
    /// Removed folders with their index in `LibraryState::folders`, in ascending index order.
    pub folders: Vec<(usize, LibraryFolder)>,
    /// Preset ids whose files are in the entry folder.
    pub brushes: Vec<String>,
    /// Membership of every brush that was in a removed folder, including brushes whose file was already gone.
    pub membership: BTreeMap<String, String>,
    pub favourites: BTreeSet<String>,
    pub stabilizers: BTreeMap<String, serde_json::Value>,
    pub collapsed: BTreeSet<String>,
}

/// Only user folders and bundles can be deleted. Imported and built-in folders are kept.
fn is_deletable(folder: &LibraryFolder) -> bool {
    matches!(folder.kind, FolderKind::User | FolderKind::Bundle)
}

/// A folder name made safe for a folder name on disk: slashes, colons and control characters become `_`.
fn label_for(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':') { '_' } else { c }).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() { "Folder".to_string() } else { trimmed.to_string() }
}

/// `parent/base`, or `parent/base-2`, `base-3`, ... for the first name not taken. Never picks an existing folder.
fn unused_dir(parent: &Path, base: &str) -> PathBuf {
    let first = parent.join(base);
    if !first.exists() {
        return first;
    }
    let mut suffix = 2;
    loop {
        let candidate = parent.join(format!("{base}-{suffix}"));
        if !candidate.exists() {
            return candidate;
        }
        suffix += 1;
    }
}

/// Moves the presets `ids` from `from` to `to`, returning `(old id, new id)` for each moved file. A file that is
/// already gone is skipped. Any other error moves the files already moved back and returns the error.
fn move_all(from: &Path, to: &Path, ids: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut moved = Vec::new();
    for id in ids {
        match preset_store::move_to(from, id, to) {
            Ok(new_id) => moved.push((id.clone(), new_id)),
            Err(PresetError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                move_back(from, to, &moved);
                return Err(error.to_string());
            }
        }
    }
    Ok(moved)
}

/// Moves files moved by `move_all` from `to` back to `from`. Errors are logged: the caller already has one to report.
fn move_back(from: &Path, to: &Path, moved: &[(String, String)]) {
    for (_, new_id) in moved.iter().rev() {
        if let Err(error) = preset_store::move_to(to, new_id, from) {
            log::warn!("could not move {new_id} back after a failed brush folder delete: {error}");
        }
    }
}

fn write_meta(dir: &Path, deletion: &Deletion) -> Result<(), String> {
    let json = serde_json::to_string_pretty(deletion).map_err(|error| error.to_string())?;
    fs::write(dir.join(META_FILE), json).map_err(|error| error.to_string())
}

fn read_meta(dir: &Path) -> Result<Deletion, String> {
    let text = fs::read_to_string(dir.join(META_FILE)).map_err(|error| error.to_string())?;
    serde_json::from_str(&text).map_err(|error| error.to_string())
}

/// Removes the folder `folder_id` and its subfolders from `state`. Their brush files move into a new
/// `.deleted/<folder>-<date>/` folder with a `deleted.json` record. `date` is `YYYY-MM-DD`, `deleted_at` is unix seconds.
/// Nothing changes when the folder cannot be deleted.
pub fn delete_folders(state: &mut LibraryState, presets_dir: &Path, folder_id: &str, date: &str, deleted_at: u64) -> Result<(PathBuf, Deletion), String> {
    let folder = state
        .folders
        .iter()
        .find(|folder| folder.id == folder_id && is_deletable(folder))
        .cloned()
        .ok_or_else(|| format!("{folder_id:?} cannot be deleted"))?;
    let removed = folder_with_children(state, folder_id);
    let removed_ids: BTreeSet<String> = removed.iter().map(|folder| folder.id.clone()).collect();
    let members: BTreeMap<String, String> = state
        .membership
        .iter()
        .filter(|(_, in_folder)| removed_ids.contains(in_folder.as_str()))
        .map(|(preset_id, in_folder)| (preset_id.clone(), in_folder.clone()))
        .collect();
    let member_ids: Vec<String> = members.keys().cloned().collect();
    let dir = unused_dir(&presets_dir.join(DELETED_DIR), &format!("{}-{date}", label_for(&folder.name)));
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let moved = move_all(presets_dir, &dir, &member_ids).inspect_err(|_| {
        let _ = fs::remove_dir(&dir);
    })?;
    let member_set: BTreeSet<&str> = member_ids.iter().map(String::as_str).collect();
    let deletion = Deletion {
        label: folder.name.clone(),
        deleted_at,
        folders: removed.iter().map(|removed_folder| (folder_index(state, &removed_folder.id), removed_folder.clone())).collect(),
        brushes: moved.iter().map(|(old_id, _)| old_id.clone()).collect(),
        membership: members,
        favourites: state.favourites.iter().filter(|id| member_set.contains(id.as_str())).cloned().collect(),
        stabilizers: state.stabilizers.iter().filter(|(id, _)| member_set.contains(id.as_str())).map(|(id, value)| (id.clone(), value.clone())).collect(),
        collapsed: state.collapsed.iter().filter(|id| removed_ids.contains(id.as_str())).cloned().collect(),
    };
    if let Err(error) = write_meta(&dir, &deletion) {
        move_back(presets_dir, &dir, &moved);
        let _ = fs::remove_dir_all(&dir);
        return Err(error);
    }
    for preset_id in &member_ids {
        forget_preset(state, preset_id);
    }
    state.folders.retain(|folder| !removed_ids.contains(&folder.id));
    for id in &removed_ids {
        state.collapsed.remove(id);
    }
    Ok((dir, deletion))
}

/// The position of folder `folder_id` in the list, or the end of the list when it is missing.
fn folder_index(state: &LibraryState, folder_id: &str) -> usize {
    state.folders.iter().position(|folder| folder.id == folder_id).unwrap_or(state.folders.len())
}

/// The first of `name`, `name 2`, `name 3`, ... that no folder in `state` has.
fn free_name(state: &LibraryState, name: &str) -> String {
    if !state.folders.iter().any(|folder| folder.name == name) {
        return name.to_string();
    }
    let mut suffix = 2;
    loop {
        let candidate = format!("{name} {suffix}");
        if !state.folders.iter().any(|folder| folder.name == candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

/// The id a restored folder gets when its own id is in use again: the next user or bundle id, as for a new folder.
fn restored_id(state: &LibraryState, folder: &LibraryFolder) -> String {
    let prefix = if folder.kind == FolderKind::Bundle { "bundle-" } else { "user-" };
    let highest = state.folders.iter().filter_map(|current| current.id.strip_prefix(prefix)?.parse::<u32>().ok()).max().unwrap_or(0);
    format!("{prefix}{}", highest + 1)
}

/// Puts a deletion back: brush files from `dir`, folders and records into `state`. A file whose name is taken now
/// comes back under a new name, and its membership, favourite and stabilizer follow it. A folder whose id is in use
/// again comes back under a new id and a free name (`name 2`), and the brushes, subfolders and collapse state follow it.
pub fn undo_deletion(state: &mut LibraryState, presets_dir: &Path, dir: &Path, deletion: &Deletion) -> Result<(), String> {
    let restored = move_all(dir, presets_dir, &deletion.brushes)?;
    let renamed_brushes: BTreeMap<&str, &str> = restored.iter().filter(|(old, new)| old != new).map(|(old, new)| (old.as_str(), new.as_str())).collect();
    let current_brush = |id: &str| renamed_brushes.get(id).map(|new| new.to_string()).unwrap_or_else(|| id.to_string());
    let mut renamed_folders: BTreeMap<String, String> = BTreeMap::new();
    for (index, folder) in &deletion.folders {
        let mut folder = folder.clone();
        if state.folders.iter().any(|current| current.id == folder.id) {
            let new_id = restored_id(state, &folder);
            renamed_folders.insert(folder.id.clone(), new_id.clone());
            folder.id = new_id;
        }
        folder.name = free_name(state, &folder.name);
        if let Some(parent) = folder.parent.as_ref().and_then(|parent| renamed_folders.get(parent)) {
            folder.parent = Some(parent.clone());
        }
        state.folders.insert((*index).min(state.folders.len()), folder);
    }
    let current_folder = |id: &str| renamed_folders.get(id).cloned().unwrap_or_else(|| id.to_string());
    for (preset_id, in_folder) in &deletion.membership {
        state.membership.insert(current_brush(preset_id), current_folder(in_folder));
    }
    for preset_id in &deletion.favourites {
        state.favourites.insert(current_brush(preset_id));
    }
    for (preset_id, value) in &deletion.stabilizers {
        state.stabilizers.insert(current_brush(preset_id), value.clone());
    }
    state.collapsed.extend(deletion.collapsed.iter().map(|id| current_folder(id)));
    Ok(())
}

/// Removes an entry's record and its empty folder after its brushes were restored. Leftover files stay in place.
fn discard_entry_dir(dir: &Path) {
    if let Err(error) = fs::remove_file(dir.join(META_FILE)) {
        log::warn!("could not remove the record of a restored brush folder: {error}");
    }
    let _ = fs::remove_dir(dir);
}

/// A plain folder name: not empty, no leading dot, no path separators or NUL. Blocks `..` and absolute paths.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', '\0'])
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_dir())
}

/// The entry folder `name` directly under `.deleted/`. Links and anything that is not a folder are refused.
fn entry_dir(presets_dir: &Path, name: &str) -> Result<PathBuf, String> {
    let path = presets_dir.join(DELETED_DIR).join(name);
    if !is_plain_name(name) || !is_real_dir(&path) {
        return Err(format!("{name:?} is not a deleted brush folder"));
    }
    Ok(path)
}

/// One entry of the "Recently deleted" area. `name` is the entry folder's name under `.deleted/`.
#[derive(Debug, Clone, PartialEq)]
pub struct DeletedEntry {
    pub name: String,
    pub deletion: Deletion,
}

/// Every readable entry, newest first. Folders without a readable record are left out and never removed.
pub fn list_entries(presets_dir: &Path) -> Vec<DeletedEntry> {
    let Ok(read) = fs::read_dir(presets_dir.join(DELETED_DIR)) else {
        return Vec::new();
    };
    let mut entries: Vec<DeletedEntry> = read
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let dir = entry_dir(presets_dir, &name).ok()?;
            let deletion = read_meta(&dir).ok()?;
            Some(DeletedEntry { name, deletion })
        })
        .collect();
    entries.sort_by(|a, b| b.deletion.deleted_at.cmp(&a.deletion.deleted_at).then_with(|| a.name.cmp(&b.name)));
    entries
}

/// `YYYY-MM-DD` for a day count since 1970-01-01 (UTC). Howard Hinnant's civil-from-days algorithm, so no date crate is needed.
pub fn date_string(days_since_epoch: i64) -> String {
    let shifted = days_since_epoch + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or(0)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedEntryDto {
    pub name: String,
    pub label: String,
    pub brush_count: usize,
    pub deleted_date: String,
}

fn entry_dto(entry: &DeletedEntry) -> DeletedEntryDto {
    DeletedEntryDto {
        name: entry.name.clone(),
        label: entry.deletion.label.clone(),
        brush_count: entry.deletion.brushes.len(),
        deleted_date: date_string((entry.deletion.deleted_at / SECS_PER_DAY) as i64),
    }
}

fn entry_dtos(presets_dir: &Path) -> Vec<DeletedEntryDto> {
    list_entries(presets_dir).iter().map(entry_dto).collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteFolderDto {
    pub library: LibraryDto,
    pub deleted: DeletedEntryDto,
}

/// Deletes a user folder or a bundle into "Recently deleted".
#[tauri::command]
pub async fn rust_brush_library_delete_folder(app: tauri::AppHandle, folder_id: String) -> Result<DeleteFolderDto, String> {
    let (presets_dir, _) = preset_commands::preset_dirs(&app)?;
    let root = resources::get_resources_root(&app);
    let deleted_at = now_secs();
    let date = date_string((deleted_at / SECS_PER_DAY) as i64);
    let mut made = None;
    let library = update(&root, |state| {
        made = Some(delete_folders(state, &presets_dir, &folder_id, &date, deleted_at)?);
        Ok(())
    })?;
    let (dir, deletion) = made.ok_or_else(|| "the deletion was not recorded".to_string())?;
    let name = dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(DeleteFolderDto { library: dto(library), deleted: entry_dto(&DeletedEntry { name, deletion }) })
}

#[tauri::command]
pub async fn rust_brush_library_deleted_list(app: tauri::AppHandle) -> Result<Vec<DeletedEntryDto>, String> {
    let (presets_dir, _) = preset_commands::preset_dirs(&app)?;
    Ok(entry_dtos(&presets_dir))
}

/// Restores a "Recently deleted" entry. Fails and keeps the entry when it cannot be restored.
#[tauri::command]
pub async fn rust_brush_library_restore_deleted(app: tauri::AppHandle, name: String) -> Result<LibraryDto, String> {
    let (presets_dir, _) = preset_commands::preset_dirs(&app)?;
    let root = resources::get_resources_root(&app);
    let dir = entry_dir(&presets_dir, &name)?;
    let deletion = read_meta(&dir)?;
    let library = update(&root, |state| undo_deletion(state, &presets_dir, &dir, &deletion))?;
    discard_entry_dir(&dir);
    Ok(dto(library))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush_library::{assign_import, create_folder, set_collapsed, set_favourite, set_stabilizer};
    use crate::preset_store::test_support::{sample, TestDir};

    /// 2024-05-01 00:00 UTC.
    const MAY_1: u64 = 1_714_521_600;

    fn write_brush(presets: &Path, id: &str, bytes: &[u8]) {
        fs::create_dir_all(presets).unwrap();
        fs::write(presets.join(id), bytes).unwrap();
    }

    fn delete(state: &mut LibraryState, presets: &Path, folder_id: &str, at: u64) -> (PathBuf, Deletion) {
        delete_folders(state, presets, folder_id, "2024-05-01", at).unwrap()
    }

    /// `Inks` (user-1) with a subfolder `Sub` (user-2), one brush in each, and `Solo` in Imported.
    fn library_with_user_folders(presets: &Path) -> LibraryState {
        write_brush(presets, "Ink.kpp", &sample());
        write_brush(presets, "Pen.kpp", &sample());
        write_brush(presets, "Solo.kpp", &sample());
        let mut state = LibraryState::default();
        create_folder(&mut state, "Inks", None).unwrap();
        create_folder(&mut state, "Sub", Some("user-1")).unwrap();
        state.membership.insert("Ink.kpp".into(), "user-1".into());
        state.membership.insert("Pen.kpp".into(), "user-2".into());
        assign_import(&mut state, "Solo.kpp", &["Solo.kpp".to_string()]);
        set_favourite(&mut state, "Ink.kpp", true);
        set_stabilizer(&mut state, "Pen.kpp", serde_json::json!({ "mode": "none" })).unwrap();
        set_collapsed(&mut state, "user-1", true).unwrap();
        state
    }

    #[test]
    fn dates_come_out_as_calendar_days() {
        assert_eq!(date_string(0), "1970-01-01");
        assert_eq!(date_string(11_017), "2000-03-01");
        assert_eq!(date_string(19_723), "2024-01-01");
        assert_eq!(date_string(19_782), "2024-02-29");
        assert_eq!(date_string((MAY_1 / SECS_PER_DAY) as i64), "2024-05-01");
    }

    #[test]
    fn folder_labels_are_safe_for_a_folder_name() {
        assert_eq!(label_for("a/b:c"), "a_b_c");
        assert_eq!(label_for("   "), "Folder");
    }

    #[test]
    fn deleting_a_user_folder_moves_its_brushes_and_writes_a_record() {
        let dir = TestDir::new("delete_user");
        let presets = dir.path().join("presets");
        let mut state = library_with_user_folders(&presets);

        let (entry, deletion) = delete(&mut state, &presets, "user-1", MAY_1);

        assert_eq!(entry, presets.join(DELETED_DIR).join("Inks-2024-05-01"));
        assert!(!presets.join("Ink.kpp").exists());
        assert_eq!(fs::read(entry.join("Ink.kpp")).unwrap(), sample());
        assert_eq!(fs::read(entry.join("Pen.kpp")).unwrap(), sample());
        assert!(presets.join("Solo.kpp").exists());
        assert_eq!(deletion.brushes, ["Ink.kpp", "Pen.kpp"]);
        assert!(entry.join(META_FILE).is_file());
        assert_eq!(state.folders.iter().map(|folder| folder.id.as_str()).collect::<Vec<_>>(), ["imported"]);
        assert!(state.favourites.is_empty() && state.stabilizers.is_empty() && state.collapsed.is_empty());
    }

    #[test]
    fn a_deleted_entry_is_listed_from_disk_after_a_restart() {
        let dir = TestDir::new("listed");
        let presets = dir.path().join("presets");
        let mut state = library_with_user_folders(&presets);
        let (entry, deletion) = delete(&mut state, &presets, "user-1", MAY_1);
        // A fresh read, as after a restart: nothing from memory is used.
        let listed = list_entries(&presets);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, entry.file_name().unwrap().to_str().unwrap());
        assert_eq!(listed[0].deletion, deletion);
    }

    #[test]
    fn restore_brings_back_the_folders_brushes_and_records_exactly() {
        let dir = TestDir::new("restore_round_trip");
        let presets = dir.path().join("presets");
        let mut state = library_with_user_folders(&presets);
        let before = state.clone();
        let (entry, _) = delete(&mut state, &presets, "user-1", MAY_1);
        let listed = list_entries(&presets).remove(0);

        undo_deletion(&mut state, &presets, &entry, &listed.deletion).unwrap();
        discard_entry_dir(&entry);

        assert_eq!(state, before);
        assert_eq!(fs::read(presets.join("Ink.kpp")).unwrap(), sample());
        assert_eq!(fs::read(presets.join("Pen.kpp")).unwrap(), sample());
        assert!(!entry.exists());
        assert!(list_entries(&presets).is_empty());
    }

    #[test]
    fn restore_puts_a_middle_folder_back_in_its_place() {
        let dir = TestDir::new("restore_middle");
        let presets = dir.path().join("presets");
        let mut state = LibraryState::default();
        create_folder(&mut state, "First", None).unwrap();
        create_folder(&mut state, "Middle", None).unwrap();
        create_folder(&mut state, "Last", None).unwrap();
        let before = state.clone();
        let (entry, deletion) = delete(&mut state, &presets, "user-2", MAY_1);
        assert_eq!(state.folders.len(), 2);
        undo_deletion(&mut state, &presets, &entry, &deletion).unwrap();
        assert_eq!(state, before);
    }

    #[test]
    fn a_second_deletion_on_the_same_day_never_overwrites_the_first() {
        let dir = TestDir::new("same_day");
        let presets = dir.path().join("presets");
        let mut state = LibraryState::default();
        write_brush(&presets, "Ink.kpp", &sample());
        create_folder(&mut state, "Inks", None).unwrap();
        state.membership.insert("Ink.kpp".into(), "user-1".into());
        let (first, _) = delete(&mut state, &presets, "user-1", MAY_1);

        write_brush(&presets, "Ink.kpp", b"a different brush");
        let second_id = create_folder(&mut state, "Inks", None).unwrap();
        state.membership.insert("Ink.kpp".into(), second_id.clone());
        let (second, _) = delete(&mut state, &presets, &second_id, MAY_1);

        assert_eq!(first.file_name().unwrap(), "Inks-2024-05-01");
        assert_eq!(second.file_name().unwrap(), "Inks-2024-05-01-2");
        assert_eq!(fs::read(first.join("Ink.kpp")).unwrap(), sample());
        assert_eq!(fs::read(second.join("Ink.kpp")).unwrap(), b"a different brush");
        assert_eq!(list_entries(&presets).len(), 2);
    }

    #[test]
    fn restore_gives_a_brush_a_new_name_when_its_file_name_is_taken_again() {
        let dir = TestDir::new("restore_collision");
        let presets = dir.path().join("presets");
        let mut state = library_with_user_folders(&presets);
        let (entry, deletion) = delete(&mut state, &presets, "user-1", MAY_1);
        // The name `Ink.kpp` is now used by a different brush, so the restored one must not replace it.
        write_brush(&presets, "Ink.kpp", b"someone else's brush");

        undo_deletion(&mut state, &presets, &entry, &deletion).unwrap();

        assert_eq!(fs::read(presets.join("Ink.kpp")).unwrap(), b"someone else's brush");
        assert_eq!(fs::read(presets.join("Ink-1.kpp")).unwrap(), sample());
        assert_eq!(state.membership.get("Ink-1.kpp").map(String::as_str), Some("user-1"));
        assert!(state.favourites.contains("Ink-1.kpp"));
        assert!(!state.favourites.contains("Ink.kpp"));
    }

    #[test]
    fn restore_gives_a_folder_a_new_id_and_a_free_name_when_its_id_is_in_use() {
        let dir = TestDir::new("restore_id_reused");
        let presets = dir.path().join("presets");
        let mut state = library_with_user_folders(&presets);
        let (entry, deletion) = delete(&mut state, &presets, "user-1", MAY_1);
        // user-1 is free again, so a new folder takes the same id and name.
        create_folder(&mut state, "Inks", None).unwrap();

        undo_deletion(&mut state, &presets, &entry, &deletion).unwrap();
        discard_entry_dir(&entry);

        let restored = state.folders.iter().find(|folder| folder.name == "Inks 2").unwrap();
        assert_eq!(restored.id, "user-2");
        let sub = state.folders.iter().find(|folder| folder.name == "Sub").unwrap();
        assert_eq!(sub.id, "user-3");
        assert_eq!(sub.parent.as_deref(), Some("user-2"));
        assert_eq!(state.membership.get("Ink.kpp").map(String::as_str), Some("user-2"));
        assert_eq!(state.membership.get("Pen.kpp").map(String::as_str), Some("user-3"));
        assert!(state.collapsed.contains("user-2"));
        assert!(list_entries(&presets).is_empty());
    }

    #[test]
    fn a_bundle_goes_to_recently_deleted_and_restores() {
        let dir = TestDir::new("bundle_delete");
        let presets = dir.path().join("presets");
        write_brush(&presets, "Bundle A.kpp", &sample());
        write_brush(&presets, "Bundle B.kpp", &sample());
        let mut state = LibraryState::default();
        assign_import(&mut state, "Ink Pack.bundle", &["Bundle A.kpp".to_string(), "Bundle B.kpp".to_string()]);
        let before = state.clone();

        let (entry, deletion) = delete(&mut state, &presets, "bundle-1", MAY_1);
        assert_eq!(entry.file_name().unwrap(), "Ink Pack-2024-05-01");
        assert!(entry.join("Bundle A.kpp").exists());
        assert!(state.folders.is_empty());

        undo_deletion(&mut state, &presets, &entry, &deletion).unwrap();
        assert_eq!(state, before);
        assert!(presets.join("Bundle B.kpp").exists());
    }

    #[test]
    fn a_brush_whose_file_is_already_gone_is_dropped_from_the_folder_without_error() {
        let dir = TestDir::new("missing_file");
        let presets = dir.path().join("presets");
        fs::create_dir_all(&presets).unwrap();
        let mut state = LibraryState::default();
        assign_import(&mut state, "Ink Pack.bundle", &["Gone.kpp".to_string()]);
        let (_, deletion) = delete(&mut state, &presets, "bundle-1", MAY_1);
        assert!(deletion.brushes.is_empty());
        assert!(state.folders.is_empty() && state.membership.is_empty());
    }

    #[test]
    fn imported_and_built_in_folders_cannot_be_deleted() {
        let dir = TestDir::new("not_deletable");
        let presets = dir.path().join("presets");
        let mut state = LibraryState::default();
        assign_import(&mut state, "Ink.kpp", &["Ink.kpp".to_string()]);
        let before = state.clone();
        assert!(delete_folders(&mut state, &presets, "imported", "2024-05-01", MAY_1).is_err());
        assert!(delete_folders(&mut state, &presets, "basic", "2024-05-01", MAY_1).is_err());
        assert_eq!(state, before);
    }

    #[test]
    fn a_blocked_deleted_folder_leaves_the_library_and_the_brushes_unchanged() {
        let dir = TestDir::new("blocked");
        let presets = dir.path().join("presets");
        let mut state = library_with_user_folders(&presets);
        let before = state.clone();
        // A file where `.deleted/` should be makes the move fail before anything moves.
        fs::write(presets.join(DELETED_DIR), b"not a folder").unwrap();
        assert!(delete_folders(&mut state, &presets, "user-1", "2024-05-01", MAY_1).is_err());
        assert_eq!(state, before);
        assert!(presets.join("Ink.kpp").exists());
    }

    #[test]
    fn folders_without_a_readable_record_are_not_listed_or_touched() {
        let dir = TestDir::new("no_record");
        let presets = dir.path().join("presets");
        let stray = presets.join(DELETED_DIR).join("Stray");
        fs::create_dir_all(&stray).unwrap();
        write_brush(&stray, "x.kpp", &sample());
        fs::write(stray.join(META_FILE), "{ not json").unwrap();
        assert!(list_entries(&presets).is_empty());
        assert!(stray.join("x.kpp").exists());
    }

    #[test]
    fn names_that_are_not_entries_are_refused_and_links_are_never_followed() {
        let dir = TestDir::new("entry_names");
        let presets = dir.path().join("presets");
        let outside = dir.path().join("outside");
        write_brush(&outside, "keep.kpp", &sample());
        fs::create_dir_all(presets.join(DELETED_DIR)).unwrap();
        std::os::unix::fs::symlink(&outside, presets.join(DELETED_DIR).join("Linked")).unwrap();
        write_brush(&presets.join(DELETED_DIR), "loose.kpp", &sample());
        for name in ["", ".", "..", "../presets", "a/b", "/tmp", "Linked", "loose.kpp", "missing"] {
            assert!(entry_dir(&presets, name).is_err(), "{name:?} must be refused");
        }
        assert!(outside.join("keep.kpp").exists());
    }
}
