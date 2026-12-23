import { describe, expect, it } from "vitest";
import { createDefaultCalligraphyPenPreset, createDefaultPresets, nativeTipGeometry } from "@/engine/drawing_app_engine";
import type { BrushPreset } from "@/types/brush";

describe("nativeTipGeometry", () => {
  it("returns the calligraphy pen's oval aspect and angle in radians", () => {
    expect(nativeTipGeometry(createDefaultCalligraphyPenPreset())).toEqual({
      aspectRatio: 0.6,
      angleRadians: 0.785,
    });
  });

  it("falls back to round and unrotated for a missing brush", () => {
    expect(nativeTipGeometry(null)).toEqual({ aspectRatio: 1.0, angleRadians: 0.0 });
  });

  it("falls back to round and unrotated for a non-pixel brush", () => {
    const other = { engineParameters: { engineId: "colorsmudge" } } as unknown as BrushPreset;
    expect(nativeTipGeometry(other)).toEqual({ aspectRatio: 1.0, angleRadians: 0.0 });
  });

  it("uses the default for generated tips that omit aspect and angle", () => {
    const preset = createDefaultPresets()[0];
    if (preset.engineParameters.engineId !== "pixelbrush") throw new Error("not pixel");
    const tip = { ...preset.engineParameters.brushTip, aspectRatio: undefined, angleRadians: undefined };
    const geometry = nativeTipGeometry({
      ...preset,
      engineParameters: { ...preset.engineParameters, brushTip: tip as never },
    });
    expect(geometry).toEqual({ aspectRatio: 1.0, angleRadians: 0.0 });
  });
});
