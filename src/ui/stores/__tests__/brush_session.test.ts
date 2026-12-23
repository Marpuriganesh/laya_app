import { describe, expect, it } from "vitest";
import { createDefaultPresets, DrawingAppEngine } from "@/engine/drawing_app_engine";
import type { PresetRepository } from "@/engine/brush/preset_repository";
import type { BrushPreset } from "@/types/brush";
import { createBrushPresetStore } from "@/ui/stores/brush_preset_store";
import { followEngine, revertActiveBrush, saveActiveBrush, saveNewActiveBrush } from "@/ui/stores/brush_session";

const ID = "studio_pen.kpp";

async function setup() {
  const files: Record<string, BrushPreset> = { [ID]: { ...createDefaultPresets()[0], presetId: ID } };
  const repository: PresetRepository = {
    list: async () => ({ presets: Object.values(files), warnings: {} }),
    overwrite: async (preset) => {
      files[preset.presetId] = preset;
    },
    saveNew: async () => ID,
    delete: async () => {},
  };
  const store = createBrushPresetStore(repository);
  await store.getState().load();
  const engine = new DrawingAppEngine(16, 16);
  engine.useSavedPresets(Object.values(store.getState().saved), ID);
  const isModified = () => ID in store.getState().tweaks;
  const resize = (size: number) => {
    engine.setBrushSize(size);
    followEngine(store, engine);
  };
  return { store, engine, files, isModified, resize };
}

const sizeOf = (preset: BrushPreset | null | undefined) =>
  preset?.engineParameters.engineId === "pixelbrush" ? preset.engineParameters.baseSizePx : undefined;

describe("brush session", () => {
  it("marks a resized brush modified, and unmodified when the size goes back", async () => {
    const { isModified, resize } = await setup();
    resize(90);
    expect(isModified()).toBe(true);
    resize(24);
    expect(isModified()).toBe(false);
  });

  it("revert brings back the saved size", async () => {
    const { store, engine, isModified, resize } = await setup();
    resize(90);
    revertActiveBrush(store, engine);
    followEngine(store, engine);
    expect(sizeOf(engine.getActiveBrush())).toBe(24);
    expect(engine.getBrushSize()).toBe(24);
    expect(isModified()).toBe(false);
  });

  it("save writes the new size to the file", async () => {
    const { store, engine, files, isModified, resize } = await setup();
    resize(90);
    await saveActiveBrush(store, engine);
    followEngine(store, engine);
    expect(sizeOf(files[ID])).toBe(90);
    expect(isModified()).toBe(false);
  });
});

describe("save new brush", () => {
  async function setupWithFiles() {
    const files: Record<string, BrushPreset> = { [ID]: { ...createDefaultPresets()[0], presetId: ID } };
    const repository: PresetRepository = {
      list: async () => ({ presets: Object.values(files), warnings: {} }),
      overwrite: async (preset) => {
        files[preset.presetId] = preset;
      },
      saveNew: async (_sourceId, preset) => {
        const newId = `new-${Object.keys(files).length}.kpp`;
        files[newId] = { ...preset, presetId: newId };
        return newId;
      },
      delete: async () => {},
    };
    const store = createBrushPresetStore(repository);
    await store.getState().load();
    const engine = new DrawingAppEngine(16, 16);
    engine.useSavedPresets(Object.values(store.getState().saved), ID);
    return { store, engine, files };
  }

  it("writes a new file with the tweaks, makes it active, and keeps the source file", async () => {
    const { store, engine, files } = await setupWithFiles();
    engine.setBrushSize(90);
    followEngine(store, engine);

    const newId = await saveNewActiveBrush(store, engine, "My Chisel");

    expect(files[newId]?.displayName).toBe("My Chisel");
    expect(sizeOf(files[newId])).toBe(90);
    expect(sizeOf(files[ID])).toBe(24);
    expect(store.getState().activePresetId).toBe(newId);
    expect(engine.getActiveBrush()?.presetId).toBe(newId);
    expect(engine.getLoadedPresets().some((p) => p.presetId === newId)).toBe(true);
  });

  it("the source brush is no longer modified after its tweaks moved into the new file", async () => {
    const { store, engine } = await setupWithFiles();
    engine.setBrushSize(90);
    followEngine(store, engine);

    await saveNewActiveBrush(store, engine, "Copy");

    expect(ID in store.getState().tweaks).toBe(false);
  });
});
