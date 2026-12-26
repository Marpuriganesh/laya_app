/**
 * Brush library grouping. Turns the loaded presets, the stored folders and the search text into the
 * folders the library shows, in order: Favourites (only when something is starred), Basic (shipped),
 * My Brushes (everything else), then the imported and bundle folders in the order they were created.
 * Pure functions only, so the rules can be tested without the UI.
 */

import type { BrushPreset } from "@/types/brush";
import type { BrushLibraryWire } from "@/ui/stores/brush_library";

export type LibraryGroupKind = "favourites" | "basic" | "mine" | "imported" | "bundle";

export interface LibraryGroup {
  /** Folder id. Built-in folders use `favourites`, `basic` or `mine`; stored folders use their own id. */
  id: string;
  name: string;
  kind: LibraryGroupKind;
  presets: BrushPreset[];
}

export const FAVOURITES_GROUP_ID = "favourites";
export const BASIC_GROUP_ID = "basic";
export const MINE_GROUP_ID = "mine";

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

const emptyGroup = (id: string, name: string, kind: LibraryGroupKind): LibraryGroup => ({ id, name, kind, presets: [] });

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
      addTo(folder.id, folder.name, folder.kind === "bundle" ? "bundle" : "imported", preset);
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
    const kind: LibraryGroupKind = folder.kind === "bundle" ? "bundle" : "imported";
    ordered.push(groups.get(folder.id) ?? emptyGroup(folder.id, folder.name, kind));
  }

  const isSearching = normalised !== "";
  return isSearching ? ordered.filter((group) => group.presets.length > 0) : ordered;
}
