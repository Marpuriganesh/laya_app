import { describe, it, expect, vi } from "vitest";
import { createTauriPresetRepository, type InvokeFn } from "../preset_repository";
import { DEFAULT_STROKE_SMOOTHING_CONFIG, type StrokeSmoothingConfig } from "@/types/brush";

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
};

function wirePreset(presetId: string, smoothingConfig: StrokeSmoothingConfig | null) {
  return {
    presetId,
    displayName: presetId,
    engineType: "pixelbrush",
    thumbnailPngData: [1, 2, 3],
    tags: ["t"],
    smoothingConfig,
    warning: null,
    engineSupported: true,
    engineParameters: ENGINE_PARAMETERS,
  };
}

/** Fake invoke: answers list with the given presets and records every call. */
function fakeInvoke(presets: unknown[]) {
  const invoke = vi.fn<InvokeFn>(async (command) => {
    if (command === "rust_preset_list") return { presets, warnings: [] };
    if (command === "rust_preset_save_new") return "new.kpp";
    return undefined;
  });
  return invoke;
}

function toBrushPreset(smoothingConfig: StrokeSmoothingConfig | null, presetId = "a.kpp") {
  return {
    presetId,
    displayName: presetId,
    engineType: "pixelbrush" as const,
    thumbnailPngData: new Uint8Array(),
    engineParameters: ENGINE_PARAMETERS as never,
    smoothingConfig: smoothingConfig ?? DEFAULT_STROKE_SMOOTHING_CONFIG,
    tags: ["t"],
  };
}

describe("createTauriPresetRepository", () => {
  it("maps engineSupported from the list output", async () => {
    const unsupported = { ...wirePreset("smudge.kpp", null), engineSupported: false };
    const invoke = fakeInvoke([wirePreset("ink.kpp", null), unsupported]);
    const result = await createTauriPresetRepository(invoke).list();
    expect(result.presets.map((preset) => preset.engineSupported)).toEqual([true, false]);
  });

  it("maps list output: thumbnail bytes and null smoothing to default", async () => {
    const invoke = fakeInvoke([wirePreset("a.kpp", null)]);
    const result = await createTauriPresetRepository(invoke).list();
    expect(result.presets[0].thumbnailPngData).toEqual(new Uint8Array([1, 2, 3]));
    expect(result.presets[0].smoothingConfig).toEqual(DEFAULT_STROKE_SMOOTHING_CONFIG);
  });

  it("sends smoothingConfig null for a null-smoothing file that still has the default", async () => {
    const invoke = fakeInvoke([wirePreset("a.kpp", null)]);
    const repository = createTauriPresetRepository(invoke);
    await repository.list();
    await repository.overwrite(toBrushPreset(null));
    expect(invoke).toHaveBeenLastCalledWith("rust_preset_overwrite", {
      preset: expect.objectContaining({ smoothingConfig: null, thumbnailPngData: [] }),
    });
  });

  it("sends the real smoothing config when it was changed, and for files that had one", async () => {
    const invoke = fakeInvoke([wirePreset("a.kpp", null), wirePreset("b.kpp", DEFAULT_STROKE_SMOOTHING_CONFIG)]);
    const repository = createTauriPresetRepository(invoke);
    await repository.list();
    const changed = { ...DEFAULT_STROKE_SMOOTHING_CONFIG, streamlineStringRadiusPx: 9 };
    await repository.overwrite(toBrushPreset(changed));
    expect(invoke).toHaveBeenLastCalledWith("rust_preset_overwrite", {
      preset: expect.objectContaining({ smoothingConfig: changed }),
    });
    await repository.overwrite(toBrushPreset(null, "b.kpp"));
    expect(invoke).toHaveBeenLastCalledWith("rust_preset_overwrite", {
      preset: expect.objectContaining({ smoothingConfig: DEFAULT_STROKE_SMOOTHING_CONFIG }),
    });
  });

  it("uses the source id's null flag for saveNew and calls the right command shapes", async () => {
    const invoke = fakeInvoke([wirePreset("a.kpp", null)]);
    const repository = createTauriPresetRepository(invoke);
    await repository.list();
    const id = await repository.saveNew("a.kpp", toBrushPreset(null, "copy.kpp"));
    expect(id).toBe("new.kpp");
    expect(invoke).toHaveBeenLastCalledWith("rust_preset_save_new", {
      sourceId: "a.kpp",
      preset: expect.objectContaining({ presetId: "copy.kpp", smoothingConfig: null }),
    });
    await repository.delete("a.kpp");
    expect(invoke).toHaveBeenLastCalledWith("rust_preset_delete", { id: "a.kpp" });
  });
});
