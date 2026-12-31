/**
 * Brush Preset Store (Zustand, vanilla)
 *
 * Krita-style preset lifecycle. `saved` mirrors the files; `adopted` holds the copy the native loader
 * read from each file (its dynamics and values are the file's, even when the listing omits them);
 * `tweaks` holds full working copies that differ from that file version. Only the repository writes to disk.
 */

import { createStore } from "zustand/vanilla";
import { normalizeStabilizerConfig, type BrushEngineParameters, type BrushPreset, type StrokeSmoothingConfig } from "@/types/brush";
import { deepEqual, type PresetRepository } from "@/engine/brush/preset_repository";

export interface BrushPresetSettingsPatch {
  displayName?: string;
  engineParameters?: Partial<BrushEngineParameters>;
  smoothingConfig?: Partial<StrokeSmoothingConfig>;
}

export interface BrushPresetState {
  saved: Record<string, BrushPreset>;
  adopted: Record<string, BrushPreset>;
  tweaks: Record<string, BrushPreset>;
  warnings: Record<string, string>;
  activePresetId: string | null;
  temporarilySaveTweaks: boolean;
  load(): Promise<void>;
  adoptLoaded(loaded: BrushPreset): void;
  select(id: string): void;
  updateSettings(patch: BrushPresetSettingsPatch): void;
  setTemporarilySaveTweaks(enabled: boolean): void;
  overwrite(): Promise<void>;
  saveNew(name: string): Promise<void>;
  reload(): void;
  rename(id: string, name: string): Promise<void>;
  remove(id: string): Promise<void>;
}

/**
 * Ids the built-in brushes had before they became the shipped `.kpp` files. A stored or passed id in the
 * old form maps to the file, so it still selects the same brush.
 */
const RETIRED_BUILTIN_IDS: Readonly<Record<string, string>> = {
  "default-studio-pen": "studio_pen.kpp",
  "default-technical-pencil": "technical_pencil.kpp",
  "default-calligraphy-pen": "calligraphy_pen.kpp",
  "default-soft-airbrush": "soft_airbrush.kpp",
};

/** The current id for a brush id, following the retired built-in ids. Any other id is returned unchanged. */
export function migrateRetiredBrushId(id: string): string {
  return Object.hasOwn(RETIRED_BUILTIN_IDS, id) ? RETIRED_BUILTIN_IDS[id] : id;
}

/** The file's version of a brush: the native loader's copy once loaded, else the listed one. */
export function selectFileVersion(state: Pick<BrushPresetState, "saved" | "adopted">, id: string): BrushPreset | undefined {
  return state.adopted[id] ?? state.saved[id];
}

/** The working copy if one exists, otherwise the file's version. */
export function selectEffectivePreset(state: BrushPresetState, id: string): BrushPreset | undefined {
  return state.tweaks[id] ?? selectFileVersion(state, id);
}

export function selectIsModified(state: BrushPresetState, id: string): boolean {
  return id in state.tweaks;
}

/**
 * Compares what a file would hold: no thumbnail, and undefined fields dropped as JSON drops them.
 * Stabilizers are compared as they run (normalized), so a legacy file and its re-saved copy compare equal.
 * A raw listing and a native-loaded copy of the same file then compare equal.
 */
function sameAsFile(candidate: BrushPreset, fileVersion: BrushPreset): boolean {
  const normalize = (preset: BrushPreset) =>
    JSON.parse(JSON.stringify({ ...preset, thumbnailPngData: null, smoothingConfig: normalizeStabilizerConfig(preset.smoothingConfig) }));
  return deepEqual(normalize(candidate), normalize(fileVersion));
}

/** Returns `tweaks` with `id` set to `candidate`, or removed when it equals the file's version. */
function withTweak(
  tweaks: Record<string, BrushPreset>,
  fileVersion: BrushPreset | undefined,
  id: string,
  candidate: BrushPreset,
): Record<string, BrushPreset> {
  const next = { ...tweaks };
  if (fileVersion !== undefined && sameAsFile(candidate, fileVersion)) {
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

/** Keeps only the tweaks that still differ from their file version. Stale ones, equal to the file, are dropped. */
function tweaksDifferingFromFile(
  tweaks: Record<string, BrushPreset>,
  saved: Record<string, BrushPreset>,
  adopted: Record<string, BrushPreset>,
): Record<string, BrushPreset> {
  return Object.fromEntries(
    Object.entries(tweaks).filter(([id, tweak]) => {
      const fileVersion = adopted[id] ?? saved[id];
      return fileVersion !== undefined && !sameAsFile(tweak, fileVersion);
    }),
  );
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
    adopted: {},
    tweaks: {},
    warnings: {},
    activePresetId: null,
    temporarilySaveTweaks: true,

    async load() {
      const fetched = await fetchSaved();
      set((state) => {
        const ids = Object.keys(fetched.saved);
        const keepActive = state.activePresetId !== null && state.activePresetId in fetched.saved;
        const adopted = Object.fromEntries(Object.entries(state.adopted).filter(([id]) => id in fetched.saved));
        return {
          saved: fetched.saved,
          adopted,
          warnings: fetched.warnings,
          tweaks: tweaksDifferingFromFile(state.tweaks, fetched.saved, adopted),
          activePresetId: keepActive ? state.activePresetId : (ids[0] ?? null),
        };
      });
    },

    /**
     * The native loader read `loaded` from its file and it is now the engine's brush. That is the file's
     * version, so it is not an edit: the tweak is dropped and the copy becomes the baseline.
     */
    adoptLoaded(loaded) {
      const id = loaded.presetId;
      if (!(id in get().saved)) return;
      set((state) => ({ adopted: { ...state.adopted, [id]: loaded }, tweaks: without(state.tweaks, id) }));
    },

    select(requestedId) {
      const state = get();
      const id = migrateRetiredBrushId(requestedId);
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
      set({ tweaks: withTweak(state.tweaks, selectFileVersion(state, activeId), activeId, candidate) });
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
        adopted: { ...get().adopted, [activeId]: effective },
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
      const adopted = get().adopted[id] === undefined
        ? get().adopted
        : { ...get().adopted, [id]: { ...get().adopted[id], displayName: name } };
      const tweak = get().tweaks[id];
      const tweaks = tweak === undefined
        ? get().tweaks
        : withTweak(get().tweaks, adopted[id] ?? renamedSaved, id, { ...tweak, displayName: name });
      set({ saved: fetched.saved, adopted, warnings: fetched.warnings, tweaks });
    },

    async remove(id) {
      await repository.delete(id);
      const fetched = await fetchSaved();
      const state = get();
      const wasActive = state.activePresetId === id;
      const remainingIds = Object.keys(fetched.saved);
      set({
        saved: fetched.saved,
        adopted: without(state.adopted, id),
        warnings: fetched.warnings,
        tweaks: without(state.tweaks, id),
        activePresetId: wasActive ? (remainingIds[0] ?? null) : state.activePresetId,
      });
    },
  }));
}
