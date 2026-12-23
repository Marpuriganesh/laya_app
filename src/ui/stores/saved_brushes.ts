/**
 * Loads the `.kpp` brushes from disk into the drawing engine, once per window.
 * Outside Tauri, or if loading fails, the built-in presets stay in place.
 * A detached window only lists them: the main window decides which brush is active.
 */

import { createTauriPresetRepository } from "@/engine/brush/preset_repository";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { followEngine, revertActiveBrush, saveActiveBrush, saveNewActiveBrush } from "@/ui/stores/brush_session";
import { createBrushPresetStore } from "@/ui/stores/brush_preset_store";
import { useBrushStore } from "@/ui/stores/brush_store";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";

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

async function loadIntoEngine(): Promise<void> {
  const { isTauri } = await import("@tauri-apps/api/core");
  if (!isTauri()) return;
  try {
    await brushPresetStore.getState().load();
    brushPresetStore.getState().select(STARTUP_PRESET_ID);
    const { saved, activePresetId, warnings } = brushPresetStore.getState();
    for (const [id, message] of Object.entries(warnings)) console.warn(`Brush ${id}: ${message}`);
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
}
