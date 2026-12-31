import { describe, expect, it, beforeEach } from "vitest";

import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { applyDetachedStudioBrush } from "@/ui/hooks/useDetachedWindowSync";
import type { BrushPreset } from "@/types/brush";
import { DEFAULT_STROKE_SMOOTHING_CONFIG } from "@/types/brush";
import { createLinearCurve } from "@/engine/math/dynamics_curve";
import { shippedPresets } from "@/engine/brush/__fixtures__/shipped_presets";

const [FIRST, SECOND] = shippedPresets();

function withSize(preset: BrushPreset, size: number): BrushPreset {
  if (preset.engineParameters.engineId !== "pixelbrush") throw new Error("not pixel");
  return { ...preset, engineParameters: { ...preset.engineParameters, baseSizePx: size } };
}

describe("applyDetachedStudioBrush (main window)", () => {
  beforeEach(() => {
    globalDrawingEngine.setActiveBrush(FIRST);
    useDocumentStore.getState().setActivePresetId(FIRST.presetId);
  });

  it("activates the draft's preset first when it is not the active one", () => {
    const draft = withSize(SECOND, 55);

    applyDetachedStudioBrush({
      type: "APPLY_STUDIO_BRUSH",
      preset: draft,
      smoothing: DEFAULT_STROKE_SMOOTHING_CONFIG,
      pressureCurve: createLinearCurve(),
    });

    expect(useDocumentStore.getState().activePresetId).toBe(SECOND.presetId);
    expect(globalDrawingEngine.getActiveBrush()?.presetId).toBe(SECOND.presetId);
    expect(globalDrawingEngine.getBrushSize()).toBe(55);
  });

  it("keeps the active preset when the draft is for it", () => {
    const draft = withSize(FIRST, 41);

    applyDetachedStudioBrush({
      type: "APPLY_STUDIO_BRUSH",
      preset: draft,
      smoothing: DEFAULT_STROKE_SMOOTHING_CONFIG,
      pressureCurve: createLinearCurve(),
    });

    expect(useDocumentStore.getState().activePresetId).toBe(FIRST.presetId);
    expect(globalDrawingEngine.getActiveBrush()?.presetId).toBe(FIRST.presetId);
    expect(globalDrawingEngine.getBrushSize()).toBe(41);
  });
});
