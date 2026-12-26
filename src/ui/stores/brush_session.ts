/**
 * Connects the drawing engine's working brush to the preset store (saved files + tweaks).
 * Every control already edits the engine's copy, so the store only has to follow it.
 */

import type { BrushPreset, StrokeSmoothingConfig } from "@/types/brush";
import { selectFileVersion, type createBrushPresetStore } from "@/ui/stores/brush_preset_store";

type PresetStore = ReturnType<typeof createBrushPresetStore>;

export interface BrushEngine {
  getActiveBrush(): BrushPreset | null;
  replacePreset(preset: BrushPreset): void;
  setRememberedStabilizer(presetId: string, config: StrokeSmoothingConfig | null): void;
}

/** Records the engine's active brush, so it counts as modified when it differs from its file. */
export function followEngine(store: PresetStore, engine: BrushEngine): void {
  const brush = engine.getActiveBrush();
  // Brushes that have no file (e.g. imported for this session) are not tracked.
  if (!brush || !(brush.presetId in store.getState().saved)) return;
  store.getState().select(brush.presetId);
  store.getState().updateSettings({
    engineParameters: brush.engineParameters,
    smoothingConfig: brush.smoothingConfig,
  });
}

/** Puts the file's version of the active brush back into the engine. */
function restoreSaved(store: PresetStore, engine: BrushEngine): void {
  const state = store.getState();
  const fileVersion = state.activePresetId === null ? undefined : selectFileVersion(state, state.activePresetId);
  if (fileVersion) engine.replacePreset(fileVersion);
}

/** After the native loader reads the active brush from its file, that copy becomes the file's version. */
export function adoptLoadedBrush(store: PresetStore, engine: BrushEngine, presetId: string): void {
  const brush = engine.getActiveBrush();
  if (brush && brush.presetId === presetId) store.getState().adoptLoaded(brush);
}

/** Reset: back to the file's brush, and its remembered stabilizer is forgotten (the file's applies again). */
export function revertActiveBrush(store: PresetStore, engine: BrushEngine): void {
  const activeId = store.getState().activePresetId;
  store.getState().reload();
  if (activeId !== null) engine.setRememberedStabilizer(activeId, null);
  restoreSaved(store, engine);
}

/**
 * Creates a new .kpp file from the active brush (with its tweaks), then makes that file the active brush.
 * The engine lists the saved files again so the new brush appears in the library. Returns the new id.
 */
export async function saveNewActiveBrush(
  store: PresetStore,
  engine: BrushEngine & { useSavedPresets(saved: readonly BrushPreset[], activeId: string | null): void },
  name: string,
): Promise<string> {
  const originalId = store.getState().activePresetId;
  const tweakedStabilizer = engine.getActiveBrush()?.smoothingConfig ?? null;
  await store.getState().saveNew(name);
  const { activePresetId, saved } = store.getState();
  if (activePresetId === null) throw new Error("Saved brush has no id");
  // The tweak moves to the new brush; the original goes back to its file's stabilizer.
  if (originalId !== null) engine.setRememberedStabilizer(originalId, null);
  if (tweakedStabilizer !== null) engine.setRememberedStabilizer(activePresetId, tweakedStabilizer);
  engine.useSavedPresets(Object.values(saved), activePresetId);
  return activePresetId;
}

/** Writes the active brush to its file. On failure the tweaks are kept and the error rethrown. */
export async function saveActiveBrush(store: PresetStore, engine: BrushEngine): Promise<void> {
  await store.getState().overwrite();
  restoreSaved(store, engine);
}
