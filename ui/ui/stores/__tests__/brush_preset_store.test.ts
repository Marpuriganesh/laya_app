import { describe, it, expect, beforeEach } from "vitest";
import type { BrushPreset } from "@/types/brush";
import { DEFAULT_STROKE_SMOOTHING_CONFIG } from "@/types/brush";
import type { PresetRepository, PresetListResult } from "@/engine/brush/preset_repository";
import {
  createBrushPresetStore,
  selectEffectivePreset,
  selectIsModified,
} from "../brush_preset_store";

const ENGINE_PARAMETERS = {
  engineId: "pixelbrush",
  brushTip: { tipType: "generated", diameter: 10, hardness: 1, aspectRatio: 1, angleRadians: 0 },
  spacingFraction: 0.1,
  baseOpacity: 1,
  baseFlow: 1,
  baseSizePx: 10,
  softness: 0,
  scatterAmplitude: 0,
  isAirbrushMode: false,
  sizeDynamics: null,
  opacityDynamics: null,
  flowDynamics: null,
  angleDynamics: null,
  scatterDynamics: null,
} as unknown as BrushPreset["engineParameters"];

function preset(id: string, displayName = id): BrushPreset {
  return {
    presetId: id,
    displayName,
    engineType: "pixelbrush",
    thumbnailPngData: null,
    engineParameters: ENGINE_PARAMETERS,
    smoothingConfig: DEFAULT_STROKE_SMOOTHING_CONFIG,
    tags: [],
  };
}

/** In-memory repository. `failNext` makes the next call reject with that method name. */
class FakeRepository implements PresetRepository {
  files = new Map<string, BrushPreset>();
  warnings: Record<string, string> = {};
  failNext: string | null = null;
  private counter = 0;

  private maybeFail(method: string) {
    if (this.failNext === method) {
      this.failNext = null;
      throw new Error(`${method} failed`);
    }
  }

  async list(): Promise<PresetListResult> {
    this.maybeFail("list");
    return { presets: [...this.files.values()].map((p) => ({ ...p })), warnings: { ...this.warnings } };
  }

  async overwrite(next: BrushPreset) {
    this.maybeFail("overwrite");
    this.files.set(next.presetId, { ...next });
  }

  async saveNew(sourceId: string, next: BrushPreset) {
    this.maybeFail("saveNew");
    if (!this.files.has(sourceId)) throw new Error("missing source");
    this.counter += 1;
    const id = `new${this.counter}.kpp`;
    this.files.set(id, { ...next, presetId: id });
    return id;
  }

  async delete(id: string) {
    this.maybeFail("delete");
    this.files.delete(id);
  }
}

describe("brush preset store", () => {
  let repository: FakeRepository;
  let store: ReturnType<typeof createBrushPresetStore>;

  beforeEach(async () => {
    repository = new FakeRepository();
    repository.files.set("a.kpp", preset("a.kpp", "Alpha"));
    repository.files.set("b.kpp", preset("b.kpp", "Beta"));
    store = createBrushPresetStore(repository);
    await store.getState().load();
  });

  it("load selects the first preset and keeps the active one on reload", async () => {
    expect(store.getState().activePresetId).toBe("a.kpp");
    store.getState().select("b.kpp");
    await store.getState().load();
    expect(store.getState().activePresetId).toBe("b.kpp");
    repository.files.delete("b.kpp");
    await store.getState().load();
    expect(store.getState().activePresetId).toBe("a.kpp");
  });

  it("load copies warnings and prunes tweaks of removed presets", async () => {
    store.getState().updateSettings({ displayName: "Changed" });
    repository.warnings = { b: "bad tip" };
    repository.files.delete("a.kpp");
    await store.getState().load();
    expect(store.getState().warnings).toEqual({ b: "bad tip" });
    expect(store.getState().tweaks).toEqual({});
  });

  it("updateSettings creates a tweak and merges partial parameters", () => {
    store.getState().updateSettings({ engineParameters: { baseOpacity: 0.5 } as never });
    const state = store.getState();
    expect(selectIsModified(state, "a.kpp")).toBe(true);
    expect(selectEffectivePreset(state, "a.kpp")?.engineParameters).toMatchObject({ baseOpacity: 0.5, baseSizePx: 10 });
    expect(state.saved["a.kpp"].engineParameters).toMatchObject({ baseOpacity: 1 });
  });

  it("a working copy equal to saved is removed from tweaks", () => {
    store.getState().updateSettings({ displayName: "Changed" });
    store.getState().updateSettings({ displayName: "Alpha" });
    expect(store.getState().tweaks).toEqual({});
    expect(selectIsModified(store.getState(), "a.kpp")).toBe(false);
  });

  it("updateSettings with no active preset does nothing", () => {
    store.setState({ activePresetId: null });
    store.getState().updateSettings({ displayName: "X" });
    expect(store.getState().tweaks).toEqual({});
  });

  it("select keeps tweaks when toggle is on, and discards them when off", () => {
    store.getState().updateSettings({ displayName: "Changed" });
    store.getState().select("b.kpp");
    expect(store.getState().tweaks["a.kpp"]).toBeDefined();

    store.getState().setTemporarilySaveTweaks(false);
    store.getState().select("a.kpp");
    expect(store.getState().tweaks["b.kpp"]).toBeUndefined();
    store.getState().updateSettings({ displayName: "Changed" });
    store.getState().select("b.kpp");
    expect(store.getState().tweaks).toEqual({});
    expect(store.getState().activePresetId).toBe("b.kpp");
  });

  it("select of an unknown id is ignored", () => {
    store.getState().select("nope.kpp");
    expect(store.getState().activePresetId).toBe("a.kpp");
  });

  it("reload drops only the active tweak", () => {
    store.getState().updateSettings({ displayName: "A2" });
    store.getState().setTemporarilySaveTweaks(true);
    store.getState().select("b.kpp");
    store.getState().updateSettings({ displayName: "B2" });
    store.getState().reload();
    expect(Object.keys(store.getState().tweaks)).toEqual(["a.kpp"]);
  });

  it("overwrite saves the effective preset, re-lists and drops the tweak", async () => {
    store.getState().updateSettings({ displayName: "Changed" });
    await store.getState().overwrite();
    expect(repository.files.get("a.kpp")?.displayName).toBe("Changed");
    expect(store.getState().saved["a.kpp"].displayName).toBe("Changed");
    expect(store.getState().tweaks).toEqual({});
  });

  it("saveNew saves under the new name, selects it and leaves the source file unchanged", async () => {
    store.getState().updateSettings({ displayName: "Changed" });
    await store.getState().saveNew("Copy");
    const state = store.getState();
    expect(state.activePresetId).toBe("new1.kpp");
    expect(state.saved["new1.kpp"].displayName).toBe("Copy");
    expect(state.tweaks).toEqual({});
    expect(repository.files.get("a.kpp")?.displayName).toBe("Alpha");
  });

  it("rename overwrites the saved version and keeps the tweak with the new name", async () => {
    store.getState().updateSettings({ engineParameters: { baseOpacity: 0.4 } as never });
    await store.getState().rename("a.kpp", "Renamed");
    const state = store.getState();
    expect(repository.files.get("a.kpp")?.displayName).toBe("Renamed");
    expect(state.saved["a.kpp"].displayName).toBe("Renamed");
    expect(state.tweaks["a.kpp"].displayName).toBe("Renamed");
    expect(state.tweaks["a.kpp"].engineParameters).toMatchObject({ baseOpacity: 0.4 });
  });

  it("remove drops the tweak and selects another preset when the active one is removed", async () => {
    store.getState().updateSettings({ displayName: "Changed" });
    await store.getState().remove("a.kpp");
    const state = store.getState();
    expect(state.saved["a.kpp"]).toBeUndefined();
    expect(state.tweaks).toEqual({});
    expect(state.activePresetId).toBe("b.kpp");
  });

  it("remove of a non-active preset keeps the active one", async () => {
    await store.getState().remove("b.kpp");
    expect(store.getState().activePresetId).toBe("a.kpp");
  });

  it("a repository error rethrows and leaves tweaks and saved unchanged", async () => {
    store.getState().updateSettings({ displayName: "Changed" });
    const before = store.getState();

    repository.failNext = "overwrite";
    await expect(store.getState().overwrite()).rejects.toThrow("overwrite failed");
    expect(store.getState().tweaks).toBe(before.tweaks);
    expect(store.getState().saved).toBe(before.saved);

    repository.failNext = "saveNew";
    await expect(store.getState().saveNew("X")).rejects.toThrow("saveNew failed");
    expect(store.getState().activePresetId).toBe("a.kpp");
    expect(store.getState().tweaks).toBe(before.tweaks);

    repository.failNext = "delete";
    await expect(store.getState().remove("a.kpp")).rejects.toThrow("delete failed");
    expect(store.getState().tweaks).toBe(before.tweaks);
    expect(store.getState().saved["a.kpp"]).toBeDefined();

    repository.failNext = "list";
    await expect(store.getState().load()).rejects.toThrow("list failed");
    expect(store.getState().saved).toBe(before.saved);
  });
});

describe("adopted file versions and stale tweaks", () => {
  it("adoptLoaded makes the loaded copy the file version and drops the tweak", async () => {
    const repo = new FakeRepository();
    repo.files.set("a.kpp", preset("a.kpp"));
    const store = createBrushPresetStore(repo);
    await store.getState().load();
    store.getState().updateSettings({ engineParameters: { baseSizePx: 50 } });
    expect(selectIsModified(store.getState(), "a.kpp")).toBe(true);
    store.getState().adoptLoaded({ ...preset("a.kpp"), displayName: "a" });
    expect(selectIsModified(store.getState(), "a.kpp")).toBe(false);
    expect(store.getState().adopted["a.kpp"]).toBeDefined();
  });

  it("adoptLoaded ignores ids that are not listed", async () => {
    const store = createBrushPresetStore(new FakeRepository());
    await store.getState().load();
    store.getState().adoptLoaded(preset("ghost.kpp"));
    expect(store.getState().adopted).toEqual({});
  });

  it("load drops stale tweaks that equal the file and keeps real ones", async () => {
    const repo = new FakeRepository();
    repo.files.set("a.kpp", preset("a.kpp"));
    const store = createBrushPresetStore(repo);
    await store.getState().load();
    const file = store.getState().saved["a.kpp"];
    store.setState({ tweaks: { "a.kpp": { ...file, thumbnailPngData: null } } });
    await store.getState().load();
    expect(store.getState().tweaks).toEqual({});
  });
});
