import { describe, expect, it } from "vitest";
import { createBrushPresetStore } from "@/ui/stores/brush_preset_store";
import type { PresetRepository } from "@/engine/brush/preset_repository";
import { revertActiveBrush, saveNewActiveBrush, type BrushEngine } from "@/ui/stores/brush_session";

import { DEFAULT_MOVING_AVERAGE_CONFIG, DEFAULT_STROKE_SMOOTHING_CONFIG, type BrushPreset, type StrokeSmoothingConfig } from "@/types/brush";
import { shippedPresets } from "@/engine/brush/__fixtures__/shipped_presets";

const [studioPen] = shippedPresets();
const original: BrushPreset = { ...studioPen, presetId: "ink.kpp", displayName: "Ink", tags: [], smoothingConfig: DEFAULT_STROKE_SMOOTHING_CONFIG };
const tweak: StrokeSmoothingConfig = {
  ...DEFAULT_STROKE_SMOOTHING_CONFIG,
  mode: "movingAverage",
  movingAverage: { ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: true, windowMs: 400 },
};

/** A store over an in-memory repository holding one brush file. */
function makeStore() {
  const files = new Map<string, BrushPreset>([[original.presetId, original]]);
  const store = createBrushPresetStore({
    list: async () => ({ presets: [...files.values()], warnings: {} }),
    overwrite: async (preset) => void files.set(preset.presetId, preset),
    saveNew: async (_source, preset) => {
      const id = `${preset.displayName}.kpp`;
      files.set(id, { ...preset, presetId: id });
      return id;
    },
    delete: async (id) => void files.delete(id),
  } satisfies PresetRepository);
  return { store, files };
}

/** An engine that keeps one remembered stabilizer per brush, like the engine and the library file. */
function makeEngine(active: BrushPreset) {
  const remembered = new Map<string, StrokeSmoothingConfig | null>();
  const engine = {
    active,
    getActiveBrush: () => engine.active,
    replacePreset: (preset: BrushPreset) => void (engine.active = preset),
    setRememberedStabilizer: (id: string, config: StrokeSmoothingConfig | null) => void remembered.set(id, config),
    useSavedPresets: (_saved: readonly BrushPreset[], activeId: string | null) => {
      if (activeId !== null) engine.active = { ...original, presetId: activeId, smoothingConfig: remembered.get(activeId) ?? original.smoothingConfig };
    },
  };
  return { engine: engine as BrushEngine & typeof engine, remembered };
}

describe("a stabilizer tweak belongs to one brush at a time", () => {
  it("Save New moves the tweak to the new brush and gives the original back its file stabilizer", async () => {
    const { store } = makeStore();
    store.getState().load();
    await store.getState().load();
    store.getState().select("ink.kpp");
    const { engine, remembered } = makeEngine({ ...original, smoothingConfig: tweak });

    await saveNewActiveBrush(store, engine, "Ink Copy");

    expect(remembered.get("ink.kpp")).toBeNull();
    expect(remembered.get("Ink Copy.kpp")).toEqual(tweak);
  });

  it("Reset forgets the brush's remembered stabilizer", async () => {
    const { store } = makeStore();
    await store.getState().load();
    store.getState().select("ink.kpp");
    const { engine, remembered } = makeEngine({ ...original, smoothingConfig: tweak });

    revertActiveBrush(store, engine);

    expect(remembered.get("ink.kpp")).toBeNull();
  });
});
