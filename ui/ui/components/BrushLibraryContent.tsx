/**
 * Brush Library Content
 * A folder rail (Favourites when any are starred, Basic, My Brushes, then imported bundles and files) beside
 * the brushes of the selected folder. While searching, the list shows matches from every folder.
 * Each row paints its stroke preview in the Rust engine. Also holds the bundle removal and the notes.
 */

import { useState, useEffect, useMemo, type FC } from "react";
import { useStore } from "zustand";
import { brushPresetStore, refreshBrushLibrary, revertBrush } from "@/ui/stores/saved_brushes";
import { brushLibraryStore, loadBrushLibrary, type LibraryFolderWire } from "@/ui/stores/brush_library";
import { groupLibraryPresets, BASIC_GROUP_ID, FAVOURITES_GROUP_ID } from "@/ui/stores/brush_library_groups";
import { createBrushSearchIndex, queryWords, type SearchableBrush } from "@/ui/stores/brush_fuzzy_search";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";
import { BrushLibraryRow } from "@/ui/components/brush_library/BrushLibraryRow";
import { BrushLibraryRail } from "@/ui/components/brush_library/BrushLibraryRail";
import { BrushLibrarySearchField } from "@/ui/components/brush_library/BrushLibrarySearchField";
import { BrushLibraryRemoveButton, BrushLibraryRemoveConfirm } from "@/ui/components/brush_library/BrushLibraryRemoveBundle";
import { BrushLibraryNotices } from "@/ui/components/brush_library/BrushLibraryNotices";
import type { BrushPreset } from "@/types/brush";

export interface BrushLibraryContentProps {
  onOpenSettings?: (preset: BrushPreset) => void;
  isSearchOpen: boolean;
  query: string;
  onQueryChange: (query: string) => void;
  onCloseSearch: () => void;
}

/** Ignores a failed library command here: the store keeps the message and the notes show it. */
const ignoreFailure = (): undefined => undefined;

/** Message for an empty list: no brushes at all, no search match, or an empty folder. */
const emptyMessage = (presetCount: number, isSearching: boolean, query: string): string => {
  if (presetCount === 0) return "No brushes yet";
  if (isSearching) return `No brushes match “${query.trim()}”`;
  return "Empty folder";
};

export const BrushLibraryContent: FC<BrushLibraryContentProps> = ({
  onOpenSettings,
  isSearchOpen,
  query,
  onQueryChange,
  onCloseSearch,
}) => {
  const [selectedGroupId, setSelectedGroupId] = useState<string>(BASIC_GROUP_ID);
  const [pendingRemoveId, setPendingRemoveId] = useState<string | null>(null);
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
  }, [pendingRemoveId, isSearchOpen]);

  const groups = useMemo(() => groupLibraryPresets(presets, library, ""), [presets, library]);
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
  // If the selected folder vanished (last favourite removed, bundle removed), fall back to the first folder.
  const selectedGroup = groups.find((group) => group.id === selectedGroupId) ?? groups[0];
  const listPresets = isSearching ? searchIndex.search(query) : selectedGroup.presets;
  const selectedFolder: LibraryFolderWire | undefined = library.folders.find((folder) => folder.id === selectedGroup.id);
  const isBundleSelected = !isSearching && selectedFolder?.kind === "bundle";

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

  const removeBundle = async (folder: LibraryFolderWire) => {
    setPendingRemoveId(null);
    try {
      await brushLibraryStore.getState().removeBundle(folder.id);
      await refreshBrushLibrary();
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
    />
  );

  return (
    <div className="flex flex-col h-full w-full select-none overflow-hidden">
      {isSearchOpen && <BrushLibrarySearchField query={query} onQueryChange={onQueryChange} onClose={onCloseSearch} />}

      <div className="flex flex-1 min-h-0">
        <BrushLibraryRail
          groups={groups}
          selectedId={selectedGroup.id}
          disabled={isSearching}
          onSelect={setSelectedGroupId}
        />

        <div className="flex flex-col flex-1 min-w-0 min-h-0">
          <div className="flex items-center gap-2 min-w-0 px-4 pt-3 pb-2 shrink-0">
            <span className="text-xs font-semibold text-zinc-800 dark:text-zinc-100 truncate min-w-0">
              {isSearching ? "Search results" : selectedGroup.name}
            </span>
            <span className="text-[10px] font-medium text-zinc-400 dark:text-zinc-500 shrink-0">{listPresets.length}</span>
            {isBundleSelected && selectedFolder && (
              <div className="ml-auto">
                <BrushLibraryRemoveButton
                  folderName={selectedGroup.name}
                  onToggle={() => setPendingRemoveId(pendingRemoveId === selectedGroup.id ? null : selectedGroup.id)}
                />
              </div>
            )}
          </div>
          {isBundleSelected && selectedFolder && pendingRemoveId === selectedGroup.id && (
            <BrushLibraryRemoveConfirm
              folderName={selectedGroup.name}
              brushCount={selectedGroup.presets.length}
              onCancel={() => setPendingRemoveId(null)}
              onRemove={() => void removeBundle(selectedFolder)}
            />
          )}

          {listPresets.length === 0 ? (
            <div className="flex flex-1 items-center justify-center text-center text-zinc-400 text-xs px-6">
              {emptyMessage(presets.length, isSearching, query)}
            </div>
          ) : (
            <div
              role="listbox"
              aria-label={isSearching ? "Search results" : selectedGroup.name}
              className="studio-scrollbar flex-1 min-h-0 overflow-y-auto overflow-x-hidden px-2 pb-2 flex flex-col"
            >
              {listPresets.map(renderRow)}
            </div>
          )}
        </div>
      </div>

      <BrushLibraryNotices />
    </div>
  );
};
