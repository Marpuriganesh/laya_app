/**
 * Brush Library Content
 * A folder rail (Favourites when any are starred, Basic, My Brushes, then imported bundles, user folders with their
 * subfolders, and Recently deleted) beside the brushes of the selected folder. While searching, the list shows matches
 * from every folder. Each row paints its stroke preview in the Rust engine. Brushes can be dragged onto a user folder.
 */

import { useState, useEffect, useMemo, type FC } from "react";
import { useStore } from "zustand";
import { brushPresetStore, revertBrush } from "@/ui/stores/saved_brushes";
import { brushLibraryStore, loadBrushLibrary, type DeletedEntryWire } from "@/ui/stores/brush_library";
import { groupLibraryPresets, railRows, FAVOURITES_GROUP_ID, type LibraryGroup } from "@/ui/stores/brush_library_groups";
import { createBrushSearchIndex, queryWords, type SearchableBrush } from "@/ui/stores/brush_fuzzy_search";
import { deleteFolderAndRefresh, restoreDeletedAndRefresh } from "@/ui/stores/brush_folder_actions";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";
import { BrushLibraryRow } from "@/ui/components/brush_library/BrushLibraryRow";
import { BrushLibraryRail, RECENTLY_DELETED_ID } from "@/ui/components/brush_library/BrushLibraryRail";
import { BrushLibrarySearchField } from "@/ui/components/brush_library/BrushLibrarySearchField";
import { BrushLibraryDeleteConfirm } from "@/ui/components/brush_library/BrushLibraryDeleteConfirm";
import { BrushLibraryRecentlyDeleted } from "@/ui/components/brush_library/BrushLibraryRecentlyDeleted";
import { BrushLibraryNotices } from "@/ui/components/brush_library/BrushLibraryNotices";
import { useBrushDrag } from "@/ui/components/brush_library/brush_drag";
import type { BrushPreset } from "@/types/brush";

export interface BrushLibraryContentProps {
  onOpenSettings?: (preset: BrushPreset) => void;
  isSearchOpen: boolean;
  query: string;
  onQueryChange: (query: string) => void;
  onCloseSearch: () => void;
  /** The selected folder id (or RECENTLY_DELETED_ID). Kept by the popover, which also uses it for the header "+". */
  selectedId: string;
  onSelectId: (id: string) => void;
}

/** Ignores a failed library command here: the store keeps the message and the notes show it. */
const ignoreFailure = (): undefined => undefined;

/** Message for an empty list: no brushes at all, no search match, or an empty folder. */
const emptyMessage = (presetCount: number, isSearching: boolean, query: string): string => {
  if (presetCount === 0) return "No brushes yet";
  if (isSearching) return `No brushes match “${query.trim()}”`;
  return "Empty folder";
};

/** The brushes in a folder and in its subfolders: what a delete takes with it. */
const brushesInFolderTree = (groups: readonly LibraryGroup[], folderId: string): number =>
  groups.filter((group) => group.id === folderId || (group.parentId === folderId && group.kind !== "bundleTag")).reduce((count, group) => count + group.presets.length, 0);

export const BrushLibraryContent: FC<BrushLibraryContentProps> = ({
  onOpenSettings,
  isSearchOpen,
  query,
  onQueryChange,
  onCloseSearch,
  selectedId,
  onSelectId,
}) => {
  const [pendingDeleteId, setPendingDeleteId] = useState<string | null>(null);
  const { activePresetId, setActivePresetId, brushSettingsRevision } = useDocumentStore();
  const tweaks = useStore(brushPresetStore, (s) => s.tweaks);
  const library = useStore(brushLibraryStore);

  // Read loaded presets from drawing engine
  const [presets, setPresets] = useState<readonly BrushPreset[]>(() =>
    globalDrawingEngine.getLoadedPresets?.() ?? []
  );

  const refreshPresets = () => {
    const loaded = globalDrawingEngine.getLoadedPresets?.() ?? [];
    setPresets([...loaded]);
    const active = globalDrawingEngine.getActiveBrush?.();
    if (active) {
      setActivePresetId(active.presetId);
    }
  };

  // Refresh whenever presets or brushSettingsRevision updates
  useEffect(() => {
    refreshPresets();
  }, [brushSettingsRevision]);

  useEffect(() => {
    void loadBrushLibrary();
  }, []);

  useEffect(() => {
    triggerNativeUiRectsSync();
  }, [pendingDeleteId, isSearchOpen]);

  const groups = useMemo(() => groupLibraryPresets(presets, library, ""), [presets, library]);
  const rows = useMemo(() => railRows(groups, library.collapsed), [groups, library.collapsed]);
  // Each brush is searched by name and by the folder it is shown in (its non-favourite group).
  const searchIndex = useMemo(() => {
    const searchable: SearchableBrush[] = [];
    for (const group of groups) {
      if (group.id === FAVOURITES_GROUP_ID) continue;
      for (const preset of group.presets) searchable.push({ preset, folderName: group.name });
    }
    return createBrushSearchIndex(searchable);
  }, [groups]);
  const isSearching = queryWords(query).length > 0;
  const isRecentlyDeleted = !isSearching && selectedId === RECENTLY_DELETED_ID;
  // If the selected folder vanished (last favourite removed, folder deleted), fall back to the first folder.
  const selectedGroup = groups.find((group) => group.id === selectedId) ?? groups[0];
  const listPresets = isSearching ? searchIndex.search(query) : selectedGroup.presets;
  const pendingGroup = groups.find((group) => group.id === pendingDeleteId) ?? null;

  const handleSelectBrush = (preset: BrushPreset) => {
    globalDrawingEngine.setActiveBrush(preset);
    setActivePresetId(preset.presetId);
  };

  const handleOpenStudioForBrush = (preset: BrushPreset) => {
    handleSelectBrush(preset);
    onOpenSettings?.(preset);
  };

  const toggleFavourite = (preset: BrushPreset) => {
    const isFavourite = library.favourites.includes(preset.presetId);
    void brushLibraryStore.getState().setFavourite(preset.presetId, !isFavourite).catch(ignoreFailure);
  };

  const dropBrush = (presetId: string, folderId: string) => {
    void brushLibraryStore.getState().moveBrush(presetId, folderId).catch(ignoreFailure);
  };
  const brushDrag = useBrushDrag(dropBrush);

  const confirmDelete = async () => {
    const folderId = pendingDeleteId;
    setPendingDeleteId(null);
    if (folderId === null) return;
    try {
      await deleteFolderAndRefresh(folderId);
    } catch {
      // The store keeps the message; the notes show it.
    }
  };

  const restore = async (entry: DeletedEntryWire) => {
    try {
      await restoreDeletedAndRefresh(entry.name);
    } catch {
      // The store keeps the message; the notes show it.
    }
  };

  const renderRow = (preset: BrushPreset) => (
    <BrushLibraryRow
      key={preset.presetId}
      preset={preset}
      isSelected={preset.presetId === activePresetId}
      isDirty={preset.presetId in tweaks}
      isFavourite={library.favourites.includes(preset.presetId)}
      onSelect={handleSelectBrush}
      onToggleFavourite={toggleFavourite}
      onOpenStudio={handleOpenStudioForBrush}
      onRevert={() => { void revertBrush(); }}
      onDragStart={brushDrag.start}
    />
  );

  const title = isSearching ? "Search results" : isRecentlyDeleted ? "Recently deleted" : selectedGroup.name;
  const count = isRecentlyDeleted ? library.deleted.length : listPresets.length;

  return (
    <div className="flex flex-col h-full w-full select-none overflow-hidden">
      {isSearchOpen && <BrushLibrarySearchField query={query} onQueryChange={onQueryChange} onClose={onCloseSearch} />}

      <div className="flex flex-1 min-h-0">
        <BrushLibraryRail
          rows={rows}
          collapsed={library.collapsed}
          selectedId={isRecentlyDeleted ? RECENTLY_DELETED_ID : selectedGroup.id}
          disabled={isSearching}
          dragOverFolderId={brushDrag.overFolderId}
          deletedCount={library.deleted.length}
          onSelect={onSelectId}
          onToggleCollapsed={(id, collapsed) => void brushLibraryStore.getState().setCollapsed(id, collapsed).catch(ignoreFailure)}
          onCreateFolder={(name, parentId) => brushLibraryStore.getState().createFolder(name, parentId)}
          onRenameFolder={(folderId, name) => brushLibraryStore.getState().renameFolder(folderId, name)}
          onRequestDelete={(group) => setPendingDeleteId(group.id)}
        />

        <div className="flex flex-col flex-1 min-w-0 min-h-0">
          <div className="flex items-center gap-2 min-w-0 px-4 pt-3 pb-2 shrink-0">
            <span className="text-xs font-semibold text-zinc-800 dark:text-zinc-100 truncate min-w-0">{title}</span>
            <span className="text-[10px] font-medium text-zinc-400 dark:text-zinc-500 shrink-0">{count}</span>
          </div>
          {pendingGroup && !isSearching && (
            <BrushLibraryDeleteConfirm
              folderName={pendingGroup.name}
              brushCount={brushesInFolderTree(groups, pendingGroup.id)}
              onCancel={() => setPendingDeleteId(null)}
              onDelete={() => void confirmDelete()}
            />
          )}

          {isRecentlyDeleted ? (
            <BrushLibraryRecentlyDeleted entries={library.deleted} onRestore={(entry) => void restore(entry)} />
          ) : listPresets.length === 0 ? (
            <div className="flex flex-1 items-center justify-center text-center text-zinc-400 text-xs px-6">
              {emptyMessage(presets.length, isSearching, query)}
            </div>
          ) : (
            <div
              role="listbox"
              aria-label={title}
              className="studio-scrollbar flex-1 min-h-0 overflow-y-auto overflow-x-hidden px-2 pb-2 flex flex-col"
            >
              {listPresets.map(renderRow)}
            </div>
          )}
        </div>
      </div>

      {brushDrag.drag && (
        <div
          data-native-ui="brush-drag"
          aria-hidden="true"
          style={{ left: brushDrag.drag.x + 12, top: brushDrag.drag.y + 12 }}
          className="pointer-events-none fixed z-50 max-w-48 truncate rounded-lg bg-zinc-800 px-2.5 py-1.5 text-xs font-medium text-white shadow-lg"
        >
          {brushDrag.drag.name}
        </div>
      )}

      <BrushLibraryNotices />
    </div>
  );
};
