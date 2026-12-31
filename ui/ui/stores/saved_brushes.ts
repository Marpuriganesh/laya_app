/**
 * Loads the `.kpp` brushes from disk into the drawing engine, once per window.
 * Outside Tauri, or if loading fails, the built-in presets stay in place.
 * A detached window only lists them: the main window decides which brush is active.
 */

import { createTauriPresetRepository } from "@/engine/brush/preset_repository";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { adoptLoadedBrush, followEngine, revertActiveBrush, saveActiveBrush, saveNewActiveBrush } from "@/ui/stores/brush_session";
import { createBrushPresetStore } from "@/ui/stores/brush_preset_store";
import { brushLibraryStore, loadBrushLibrary } from "@/ui/stores/brush_library";
import { clearBrushPreviewCache } from "@/ui/stores/brush_preview_cache";
import { useBrushStore } from "@/ui/stores/brush_store";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import {
  brushNoticeStore,
  importBrushFiles as importFiles,
  importBrushPaths as importPaths,
  isBrushFileName,
} from "@/ui/stores/brush_import";

const STARTUP_PRESET_ID = "studio_pen.kpp";

export const brushPresetStore = createBrushPresetStore(
  createTauriPresetRepository(async (command, args) => {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke(command, args);
  }),
);

function isDetachedWindow(): boolean {
  return new URLSearchParams(window.location.search).has("detached");
}

/** Lists the library from disk, selects `selectId` and makes it the engine's active brush. */
async function reloadLibrary(selectId: string): Promise<void> {
  await brushPresetStore.getState().load();
  brushPresetStore.getState().select(selectId);
  const { saved } = brushPresetStore.getState();
  globalDrawingEngine.useSavedPresets(Object.values(saved), selectId);
  useBrushStore.getState().bumpBrushSettingsRevision();
  clearBrushPreviewCache();
  await loadLibraryStabilizers();
}

/** Loads the library, then hands each brush's remembered stabilizer to the engine. */
async function loadLibraryStabilizers(): Promise<void> {
  await loadBrushLibrary();
  globalDrawingEngine.setRememberedStabilizers(brushLibraryStore.getState().stabilizers);
}

/**
 * Reloads the list after a bundle folder was removed. The active brush keeps its live tweaks,
 * unless its own file was removed: then the first remaining brush becomes active.
 */
export async function refreshBrushLibrary(): Promise<void> {
  const previousActiveId = brushPresetStore.getState().activePresetId;
  await brushPresetStore.getState().load();
  const { saved, activePresetId } = brushPresetStore.getState();
  if (activePresetId === null) return;
  const activeWasRemoved = previousActiveId !== null && !(previousActiveId in saved);
  globalDrawingEngine.useSavedPresets(Object.values(saved), activeWasRemoved ? activePresetId : null);
  useBrushStore.getState().bumpBrushSettingsRevision();
  clearBrushPreviewCache();
}

/** Imports picked brush files (bytes). The library reloads and selects the first imported brush. */
export function importBrushFiles(files: readonly File[]): Promise<void> {
  return importFiles(files, reloadLibrary);
}

/** Imports brush files by path. Dropped files come this way. */
export function importBrushPaths(paths: readonly string[]): Promise<void> {
  return importPaths(paths, reloadLibrary);
}

/** Dropped .kpp, .bundle or .abr files are imported. Other dropped files are ignored. Main window only. */
async function listenForBrushDrops(): Promise<void> {
  const { getCurrentWebview } = await import("@tauri-apps/api/webview");
  await getCurrentWebview().onDragDropEvent((event) => {
    if (event.payload.type !== "drop") return;
    const brushPaths = event.payload.paths.filter(isBrushFileName);
    if (brushPaths.length > 0) void importBrushPaths(brushPaths);
  });
}

async function loadIntoEngine(): Promise<void> {
  const { isTauri } = await import("@tauri-apps/api/core");
  if (!isTauri()) return;
  globalDrawingEngine.setOnNativeLoadListener((presetId, result) => {
    if (result.engineSupported) adoptLoadedBrush(brushPresetStore, globalDrawingEngine, presetId);
    brushNoticeStore.getState().setLoadNotice({ presetId, engineSupported: result.engineSupported, ignored: result.ignored });
  });
  globalDrawingEngine.setOnStabilizerChangedListener((presetId, stabilizer) => {
    const write = stabilizer === null
      ? brushLibraryStore.getState().clearStabilizer(presetId)
      : brushLibraryStore.getState().setStabilizer(presetId, stabilizer);
    write.catch((err) => console.warn("Stabilizer not saved:", err));
  });
  if (!isDetachedWindow()) {
    listenForBrushDrops().catch((err) => console.warn("Brush drop listener unavailable:", err));
  }
  try {
    await brushPresetStore.getState().load();
    brushPresetStore.getState().select(STARTUP_PRESET_ID);
    const { saved, activePresetId, warnings } = brushPresetStore.getState();
    for (const [id, message] of Object.entries(warnings)) console.warn(`Brush ${id}: ${message}`);
    await loadLibraryStabilizers();
    if (activePresetId === null) return;
    globalDrawingEngine.useSavedPresets(Object.values(saved), isDetachedWindow() ? null : activePresetId);
    useBrushStore.getState().bumpBrushSettingsRevision();
    // Only the main window owns brush state.
    if (!isDetachedWindow()) useBrushStore.subscribe(() => followEngine(brushPresetStore, globalDrawingEngine));
  } catch (err) {
    console.warn("Failed to load saved brushes:", err);
  }
}

let loading: Promise<void> | null = null;

export function loadSavedBrushes(): Promise<void> {
  loading ??= loadIntoEngine();
  return loading;
}

export function revertBrush(): void {
  revertActiveBrush(brushPresetStore, globalDrawingEngine);
  useBrushStore.getState().bumpBrushSettingsRevision();
}

/** Writes the active brush to its file. Resolves true when the file was written. */
export async function saveBrush(): Promise<boolean> {
  let written = true;
  try {
    await saveActiveBrush(brushPresetStore, globalDrawingEngine);
  } catch (err) {
    written = false;
    console.warn("Failed to save brush:", err);
  }
  useBrushStore.getState().bumpBrushSettingsRevision();
  clearBrushPreviewCache();
  return written;
}

/** Creates a new brush file from the active brush and makes it the active brush in this window. */
export async function saveNewBrush(name: string): Promise<void> {
  try {
    const newId = await saveNewActiveBrush(brushPresetStore, globalDrawingEngine, name);
    useDocumentStore.getState().setActivePresetId(newId);
  } catch (err) {
    console.warn("Failed to save new brush:", err);
  }
  useBrushStore.getState().bumpBrushSettingsRevision();
  clearBrushPreviewCache();
}
