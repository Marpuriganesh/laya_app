/**
 * Brush library grouping. Turns the loaded presets, the stored folders and the search text into the
 * folders the library shows, in order: Favourites (only when something is starred), Basic (shipped),
 * My Brushes (everything else), then the imported and bundle folders in the order they were created.
 * Pure functions only, so the rules can be tested without the UI.
 */

import type { BrushPreset } from "@/types/brush";
import type { BrushLibraryWire, LibraryFolderWire } from "@/ui/stores/brush_library";

export type LibraryGroupKind = "favourites" | "basic" | "mine" | "imported" | "bundle" | "user" | "bundleTag";

export interface LibraryGroup {
  /** Folder id. Built-in folders use `favourites`, `basic` or `mine`; stored folders use their own id. */
  id: string;
  name: string;
  kind: LibraryGroupKind;
  /** The folder this subfolder sits in: a top-level user folder, or a bundle for a tag. Null for top-level folders. */
  parentId: string | null;
  presets: BrushPreset[];
}

/** One row of the folder rail: a top-level folder (depth 0) or a subfolder (depth 1). */
export interface RailRow {
  group: LibraryGroup;
  depth: 0 | 1;
}

/** The longest folder name, in characters. Matches the limit in Rust (`MAX_FOLDER_NAME_CHARS`). */
export const MAX_FOLDER_NAME_CHARS = 40;

export const FAVOURITES_GROUP_ID = "favourites";
export const BASIC_GROUP_ID = "basic";
export const MINE_GROUP_ID = "mine";

/** The id of a bundle's tag subfolder. Not a stored folder id, so it never reaches Rust. */
export function bundleTagGroupId(bundleId: string, tag: string): string {
  return `${bundleId}#tag:${tag}`;
}

/**
 * The tag subfolders of a bundle: one per tag, in the bundle's tag order. Each lists the bundle's brushes that carry
 * the tag. A brush with several tags is in each of them; a brush with none is only at bundle level.
 */
export function bundleTagGroups(folder: LibraryFolderWire, bundlePresets: readonly BrushPreset[]): LibraryGroup[] {
  return (folder.tags ?? []).map((tag) => ({
    id: bundleTagGroupId(folder.id, tag),
    name: tag,
    kind: "bundleTag",
    parentId: folder.id,
    presets: bundlePresets.filter((preset) => folder.brushTags?.[preset.presetId]?.includes(tag) === true),
  }));
}

/** The search text, trimmed and lower-cased. Empty means no search. */
export function normaliseQuery(query: string): string {
  return query.trim().toLowerCase();
}

/** True when the brush's name contains the normalised query. An empty query matches everything. */
export function matchesQuery(preset: BrushPreset, normalisedQuery: string): boolean {
  if (normalisedQuery === "") return true;
  return preset.displayName.toLowerCase().includes(normalisedQuery);
}

/** Whether a group's rows are visible. A search always opens every group so matches are never hidden. */
export function isGroupOpen(groupId: string, collapsed: readonly string[], isSearching: boolean): boolean {
  return isSearching || !collapsed.includes(groupId);
}

const emptyGroup = (id: string, name: string, kind: LibraryGroupKind): LibraryGroup => ({ id, name, kind, parentId: null, presets: [] });

/**
 * A folder name as the library stores it: trimmed, 1 to 40 characters, no slashes, backslashes or control characters.
 * Mirrors `validate_folder_name` in rust/app/src/brush_library.rs.
 */
export function validateFolderName(name: string): { ok: true; name: string } | { ok: false; error: string } {
  const trimmed = name.trim();
  if (trimmed === "") return { ok: false, error: "Type a name" };
  if ([...trimmed].length > MAX_FOLDER_NAME_CHARS) return { ok: false, error: `Use ${MAX_FOLDER_NAME_CHARS} characters or fewer` };
  if (/[/\\\p{Cc}]/u.test(trimmed)) return { ok: false, error: "Slashes and control characters are not allowed" };
  return { ok: true, name: trimmed };
}

/**
 * The folder rail in order: each top-level folder, followed by its subfolders. Subfolders are listed only when
 * their parent is not collapsed. Favourites has no subfolders.
 */
export function railRows(groups: readonly LibraryGroup[], collapsed: readonly string[]): RailRow[] {
  const rows: RailRow[] = [];
  for (const group of groups) {
    if (group.parentId !== null) continue;
    rows.push({ group, depth: 0 });
    if (collapsed.includes(group.id)) continue;
    for (const child of groups) {
      if (child.parentId === group.id) rows.push({ group: child, depth: 1 });
    }
  }
  return rows;
}

/**
 * The folders to show for the given presets and search text.
 * A preset appears in Favourites (when starred) and in one folder of its own. Basic and My Brushes are
 * always listed. Favourites is listed only when a preset in it matches. While searching, folders
 * without a match are left out.
 */
export function groupLibraryPresets(
  presets: readonly BrushPreset[],
  library: BrushLibraryWire,
  query: string,
): LibraryGroup[] {
  const normalised = normaliseQuery(query);
  const visible = presets.filter((preset) => matchesQuery(preset, normalised));
  const folderById = new Map(library.folders.map((folder) => [folder.id, folder]));
  const favourites = new Set(library.favourites);
  const shipped = new Set(library.shipped);

  const groups = new Map<string, LibraryGroup>();
  const addTo = (id: string, name: string, kind: LibraryGroupKind, preset: BrushPreset) => {
    const group = groups.get(id) ?? emptyGroup(id, name, kind);
    group.presets.push(preset);
    groups.set(id, group);
  };

  for (const preset of visible) {
    if (favourites.has(preset.presetId)) addTo(FAVOURITES_GROUP_ID, "Favourites", "favourites", preset);
    const folderId = library.membership[preset.presetId];
    const folder = folderId === undefined ? undefined : folderById.get(folderId);
    if (folder) {
      addTo(folder.id, folder.name, folder.kind === "bundle" ? "bundle" : folder.kind === "user" ? "user" : "imported", preset);
    } else if (shipped.has(preset.presetId)) {
      addTo(BASIC_GROUP_ID, "Basic", "basic", preset);
    } else {
      addTo(MINE_GROUP_ID, "My Brushes", "mine", preset);
    }
  }

  const ordered: LibraryGroup[] = [];
  const favouritesGroup = groups.get(FAVOURITES_GROUP_ID);
  if (favouritesGroup) ordered.push(favouritesGroup);
  ordered.push(groups.get(BASIC_GROUP_ID) ?? emptyGroup(BASIC_GROUP_ID, "Basic", "basic"));
  ordered.push(groups.get(MINE_GROUP_ID) ?? emptyGroup(MINE_GROUP_ID, "My Brushes", "mine"));
  for (const folder of library.folders) {
    const kind: LibraryGroupKind = folder.kind === "bundle" ? "bundle" : folder.kind === "user" ? "user" : "imported";
    const group = groups.get(folder.id) ?? emptyGroup(folder.id, folder.name, kind);
    ordered.push({ ...group, parentId: folder.parent ?? null });
    if (folder.kind === "bundle") ordered.push(...bundleTagGroups(folder, group.presets));
  }

  const isSearching = normalised !== "";
  return isSearching ? ordered.filter((group) => group.presets.length > 0) : ordered;
}
