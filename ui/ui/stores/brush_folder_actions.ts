/**
 * Folder and brush actions that also reload the brushes in the engine: a delete, a restore or a new brush changes
 * which `.kpp` files are in the presets folder. The library store keeps the folder records; this file keeps the engine in step.
 */

import { brushLibraryStore } from "@/ui/stores/brush_library";
import { refreshBrushLibrary } from "@/ui/stores/saved_brushes";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import type { BrushPreset } from "@/types/brush";

/**
 * Makes a brush in `folderId` (null: My Brushes) from the default brush, and makes it the active brush.
 * Resolves with the new brush, so the caller can open it in Brush Studio. Null when the engine does not have it yet.
 */
export async function createBrushInFolder(folderId: string | null): Promise<BrushPreset | null> {
  const presetId = await brushLibraryStore.getState().newBrush(folderId);
  await refreshBrushLibrary();
  const preset = globalDrawingEngine.getLoadedPresets?.().find((loaded) => loaded.presetId === presetId) ?? null;
  if (preset) globalDrawingEngine.setActiveBrush(preset);
  return preset;
}

/** Moves a folder to Recently deleted and drops its brushes from the engine. */
export async function deleteFolderAndRefresh(folderId: string): Promise<void> {
  await brushLibraryStore.getState().deleteFolder(folderId);
  await refreshBrushLibrary();
}

/** Restores a "Recently deleted" entry and loads its brushes into the engine again. */
export async function restoreDeletedAndRefresh(name: string): Promise<void> {
  await brushLibraryStore.getState().restoreDeleted(name);
  await refreshBrushLibrary();
}
