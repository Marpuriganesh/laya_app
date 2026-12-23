/**
 * Brush Preset Store (Zustand, vanilla)
 *
 * Krita-style preset lifecycle. `saved` mirrors the files; `tweaks` holds full
 * working copies that differ from the saved version. Only the repository writes to disk.
 */

import { createStore } from "zustand/vanilla";
import type { BrushEngineParameters, BrushPreset, StrokeSmoothingConfig } from "@/types/brush";
import { deepEqual, type PresetRepository } from "@/engine/brush/preset_repository";

export interface BrushPresetSettingsPatch {
  displayName?: string;
  engineParameters?: Partial<BrushEngineParameters>;
  smoothingConfig?: Partial<StrokeSmoothingConfig>;
}

export interface BrushPresetState {
  saved: Record<string, BrushPreset>;
  tweaks: Record<string, BrushPreset>;
  warnings: Record<string, string>;
  activePresetId: string | null;
  temporarilySaveTweaks: boolean;
  load(): Promise<void>;
  select(id: string): void;
  updateSettings(patch: BrushPresetSettingsPatch): void;
  setTemporarilySaveTweaks(enabled: boolean): void;
  overwrite(): Promise<void>;
  saveNew(name: string): Promise<void>;
  reload(): void;
  rename(id: string, name: string): Promise<void>;
  remove(id: string): Promise<void>;
}

/** The working copy if one exists, otherwise the saved preset. */
export function selectEffectivePreset(state: BrushPresetState, id: string): BrushPreset | undefined {
  return state.tweaks[id] ?? state.saved[id];
}

export function selectIsModified(state: BrushPresetState, id: string): boolean {
  return id in state.tweaks;
}

/** Returns `tweaks` with `id` set to `candidate`, or removed when it equals the saved preset. */
function withTweak(
  tweaks: Record<string, BrushPreset>,
  saved: Record<string, BrushPreset>,
  id: string,
  candidate: BrushPreset,
): Record<string, BrushPreset> {
  const next = { ...tweaks };
  if (deepEqual(candidate, saved[id])) {
    delete next[id];
  } else {
    next[id] = candidate;
  }
  return next;
}

function without(record: Record<string, BrushPreset>, id: string): Record<string, BrushPreset> {
  const next = { ...record };
  delete next[id];
  return next;
}

function byId(presets: BrushPreset[]): Record<string, BrushPreset> {
  return Object.fromEntries(presets.map((preset) => [preset.presetId, preset]));
}

export function createBrushPresetStore(repository: PresetRepository) {
  /** Lists from the repository and returns the saved map and warnings without touching state. */
  async function fetchSaved() {
    const listed = await repository.list();
    return { saved: byId(listed.presets), warnings: listed.warnings };
  }

  return createStore<BrushPresetState>()((set, get) => ({
    saved: {},
    tweaks: {},
    warnings: {},
    activePresetId: null,
    temporarilySaveTweaks: true,

    async load() {
      const fetched = await fetchSaved();
      set((state) => {
        const ids = Object.keys(fetched.saved);
        const keepActive = state.activePresetId !== null && state.activePresetId in fetched.saved;
        const tweaks = Object.fromEntries(Object.entries(state.tweaks).filter(([id]) => id in fetched.saved));
        return {
          saved: fetched.saved,
          warnings: fetched.warnings,
          tweaks,
          activePresetId: keepActive ? state.activePresetId : (ids[0] ?? null),
        };
      });
    },

    select(id) {
      const state = get();
      if (!(id in state.saved) || id === state.activePresetId) return;
      const previousId = state.activePresetId;
      const discardPrevious = !state.temporarilySaveTweaks && previousId !== null;
      set({
        activePresetId: id,
        tweaks: discardPrevious ? without(state.tweaks, previousId) : state.tweaks,
      });
    },

    updateSettings(patch) {
      const state = get();
      const activeId = state.activePresetId;
      const base = activeId === null ? undefined : selectEffectivePreset(state, activeId);
      if (activeId === null || base === undefined) return;
      const candidate: BrushPreset = {
        ...base,
        displayName: patch.displayName ?? base.displayName,
        engineParameters: { ...base.engineParameters, ...patch.engineParameters } as BrushEngineParameters,
        smoothingConfig: { ...base.smoothingConfig, ...patch.smoothingConfig },
      };
      set({ tweaks: withTweak(state.tweaks, state.saved, activeId, candidate) });
    },

    setTemporarilySaveTweaks(enabled) {
      set({ temporarilySaveTweaks: enabled });
    },

    async overwrite() {
      const state = get();
      const activeId = state.activePresetId;
      const effective = activeId === null ? undefined : selectEffectivePreset(state, activeId);
      if (activeId === null || effective === undefined) return;
      await repository.overwrite(effective);
      const fetched = await fetchSaved();
      set({
        saved: fetched.saved,
        warnings: fetched.warnings,
        tweaks: without(get().tweaks, activeId),
      });
    },

    async saveNew(name) {
      const state = get();
      const sourceId = state.activePresetId;
      const effective = sourceId === null ? undefined : selectEffectivePreset(state, sourceId);
      if (sourceId === null || effective === undefined) return;
      const newId = await repository.saveNew(sourceId, { ...effective, displayName: name });
      const fetched = await fetchSaved();
      set({
        saved: fetched.saved,
        warnings: fetched.warnings,
        activePresetId: newId,
        tweaks: without(get().tweaks, sourceId),
      });
    },

    reload() {
      const activeId = get().activePresetId;
      if (activeId === null) return;
      set({ tweaks: without(get().tweaks, activeId) });
    },

    async rename(id, name) {
      const state = get();
      const savedPreset = state.saved[id];
      if (savedPreset === undefined) return;
      const renamedSaved = { ...savedPreset, displayName: name };
      await repository.overwrite(renamedSaved);
      const fetched = await fetchSaved();
      const tweak = get().tweaks[id];
      const tweaks = tweak === undefined
        ? get().tweaks
        : withTweak(get().tweaks, fetched.saved, id, { ...tweak, displayName: name });
      set({ saved: fetched.saved, warnings: fetched.warnings, tweaks });
    },

    async remove(id) {
      await repository.delete(id);
      const fetched = await fetchSaved();
      const state = get();
      const wasActive = state.activePresetId === id;
      const remainingIds = Object.keys(fetched.saved);
      set({
        saved: fetched.saved,
        warnings: fetched.warnings,
        tweaks: without(state.tweaks, id),
        activePresetId: wasActive ? (remainingIds[0] ?? null) : state.activePresetId,
      });
    },
  }));
}
