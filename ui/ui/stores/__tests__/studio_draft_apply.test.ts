import { describe, expect, it, beforeEach, afterEach, vi } from "vitest";
import { globalRustBrushBridge } from "@/engine/brush/rust_brush_bridge";
import { createDefaultCalligraphyPenPreset, createDefaultPresets } from "@/engine/drawing_app_engine";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { applyStudioDraft } from "@/ui/stores/studio_draft_apply";
import type { BrushPreset } from "@/types/brush";
import { DEFAULT_STROKE_SMOOTHING_CONFIG } from "@/types/brush";
import { createLinearCurve } from "@/engine/math/dynamics_curve";

function pixelParams(preset: BrushPreset) {
  if (preset.engineParameters.engineId !== "pixelbrush") throw new Error("not pixel");
  return preset.engineParameters;
}

describe("applyStudioDraft", () => {
  beforeEach(() => {
    const [first] = createDefaultPresets();
    globalDrawingEngine.setActiveBrush(first);
  });

  it("changes the engine's active brush to the draft's size, opacity and softness", () => {
    const base = globalDrawingEngine.getActiveBrush()!;
    const draft: BrushPreset = {
      ...base,
      engineParameters: { ...pixelParams(base), baseSizePx: 77, baseOpacity: 0.4, softness: 0.3 },
    };

    applyStudioDraft(draft, DEFAULT_STROKE_SMOOTHING_CONFIG, createLinearCurve());

    const active = globalDrawingEngine.getActiveBrush()!;
    expect(pixelParams(active).baseSizePx).toBe(77);
    expect(pixelParams(active).baseOpacity).toBeCloseTo(0.4);
    expect(globalDrawingEngine.getBrushSize()).toBe(77);
    expect(useDocumentStore.getState().brushSize).toBe(77);
    expect(useDocumentStore.getState().brushOpacity).toBeCloseTo(0.4);
  });

  it("ignores non-pixel brushes without touching the engine", () => {
    const base = globalDrawingEngine.getActiveBrush()!;
    const before = globalDrawingEngine.getBrushSize();
    const colorSmudge = {
      ...base,
      engineParameters: { engineId: "colorsmudge" },
    } as unknown as BrushPreset;

    expect(() =>
      applyStudioDraft(colorSmudge, DEFAULT_STROKE_SMOOTHING_CONFIG, createLinearCurve())
    ).not.toThrow();
    expect(globalDrawingEngine.getBrushSize()).toBe(before);
  });
});

describe("applyStudioDraft native stroke config", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    globalDrawingEngine.setBlendMode("normal");
  });

  function nativeConfigCalls(spy: ReturnType<typeof vi.spyOn>) {
    return spy.mock.calls.map((call: unknown[]) => call[0] as Record<string, unknown>);
  }

  it("sends the engine's foreground color, not black", () => {
    const spy = vi.spyOn(globalRustBrushBridge, "setBrushConfig").mockResolvedValue(undefined);
    globalDrawingEngine.setForegroundColor(255, 128, 0, 1.0);
    const [first] = createDefaultPresets();

    applyStudioDraft(first, DEFAULT_STROKE_SMOOTHING_CONFIG, createLinearCurve());

    expect(nativeConfigCalls(spy).at(-1)?.color).toEqual([255, 128, 0, 255]);
  });

  it("keeps the erase state of the engine", () => {
    const spy = vi.spyOn(globalRustBrushBridge, "setBrushConfig").mockResolvedValue(undefined);
    const [first] = createDefaultPresets();

    globalDrawingEngine.setBlendMode("erase");
    applyStudioDraft(first, DEFAULT_STROKE_SMOOTHING_CONFIG, createLinearCurve());
    expect(nativeConfigCalls(spy).at(-1)?.is_erase).toBe(true);

    globalDrawingEngine.setBlendMode("normal");
    applyStudioDraft(first, DEFAULT_STROKE_SMOOTHING_CONFIG, createLinearCurve());
    expect(nativeConfigCalls(spy).at(-1)?.is_erase).toBe(false);
  });

  it("sends the calligraphy tip's aspect ratio and angle in radians", () => {
    const spy = vi.spyOn(globalRustBrushBridge, "setBrushConfig").mockResolvedValue(undefined);
    const calligraphy = createDefaultCalligraphyPenPreset();

    applyStudioDraft(calligraphy, DEFAULT_STROKE_SMOOTHING_CONFIG, createLinearCurve());

    const tip = pixelParams(calligraphy).brushTip;
    expect(tip.tipType).toBe("generated");
    const sent = nativeConfigCalls(spy);
    expect(sent.length).toBeGreaterThan(0);
    for (const config of sent) {
      expect(config.aspect_ratio).toBeCloseTo(0.6);
      expect(config.angle_radians).toBeCloseTo(0.785);
    }
  });

  it("does not reset the native tip with a write that has no tip fields", () => {
    const spy = vi.spyOn(globalRustBrushBridge, "setBrushConfig").mockResolvedValue(undefined);
    applyStudioDraft(createDefaultCalligraphyPenPreset(), DEFAULT_STROKE_SMOOTHING_CONFIG, createLinearCurve());

    for (const config of nativeConfigCalls(spy)) {
      expect(config.aspect_ratio).toBeDefined();
      expect(config.angle_radians).toBeDefined();
    }
  });
});
