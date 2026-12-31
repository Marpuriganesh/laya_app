import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { buildOpeningDraft, cloneDraft } from "@/ui/hooks/useBrushStudioDraft";
import { applyStudioDraft } from "@/ui/stores/studio_draft_apply";
import type { BrushPreset, PixelBrushParameters } from "@/types/brush";
import { shippedPresetFixture } from "@/engine/brush/__fixtures__/shipped_presets";

const invokeMock = vi.hoisted(() => vi.fn());

async function flush(): Promise<void> {
  for (let tick = 0; tick < 10; tick++) {
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  }
}

function callsTo(command: string): Array<Record<string, unknown>> {
  return invokeMock.mock.calls
    .filter(([name]) => name === command)
    .map(([, args]) => JSON.parse(JSON.stringify(args ?? {})) as Record<string, unknown>);
}

function kppPreset(): BrushPreset {
  return { ...shippedPresetFixture("studio_pen.kpp"), presetId: "ink.kpp", displayName: "ink.kpp" };
}

beforeAll(() => {
  vi.stubGlobal("window", {
    __TAURI_INTERNALS__: { invoke: (command: string, args?: unknown) => invokeMock(command, args) },
  });
});

afterAll(() => {
  vi.unstubAllGlobals();
});

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (command: string) => {
    if (command === "rust_brush_load_preset") {
      return {
        engineSupported: true, ignored: [], size: 7, opacity: 0.5, flow: 0.8, softness: 0.2,
        spacing: 0.3, autoSpacing: false, fixedSpacing: 0.3, autoSpacingCoeff: 2.5, dynamicsCurves: [],
      };
    }
    return undefined;
  });
});

function editParams(preset: BrushPreset, updates: Partial<PixelBrushParameters>): BrushPreset {
  const params = preset.engineParameters as PixelBrushParameters;
  return { ...preset, engineParameters: { ...params, ...updates } };
}

describe("a .kpp brush's spacing edits go to the native engine without releasing it", () => {
  it("loads the file's fixed spacing and coefficient, both kept for the Studio", async () => {
    globalDrawingEngine.setActiveBrush(kppPreset());
    await flush();
    const params = globalDrawingEngine.getActiveBrush()!.engineParameters as PixelBrushParameters;
    expect(params.autoSpacing).toBe(false);
    expect(params.fixedSpacingFraction).toBe(0.3);
    expect(params.autoSpacingCoeff).toBe(2.5);
  });

  it("turning Auto on sends the coefficient and the flag, and nothing releases the brush", async () => {
    globalDrawingEngine.setActiveBrush(kppPreset());
    await flush();
    invokeMock.mockClear();

    const opening = buildOpeningDraft(globalDrawingEngine.getActiveBrush()!);
    const draft = cloneDraft(opening);
    draft.preset = editParams(draft.preset, { autoSpacing: true, spacingFraction: 2.5 });
    applyStudioDraft(draft.preset, draft.smoothing, draft.pressureCurve);
    await flush();

    expect(callsTo("rust_studio_set")).toEqual([
      { presetId: "ink.kpp", change: { field: "spacing", value: 2.5, auto: true } },
    ]);
    expect(callsTo("rust_brush_clear_dynamics")).toEqual([]);
    expect(callsTo("rust_resource_set_active_tip")).toEqual([]);
    expect(callsTo("rust_brush_load_preset")).toEqual([]);
  });

  it("an unchanged apply sends no spacing command", async () => {
    globalDrawingEngine.setActiveBrush(kppPreset());
    await flush();
    invokeMock.mockClear();

    const opening = buildOpeningDraft(globalDrawingEngine.getActiveBrush()!);
    applyStudioDraft(opening.preset, opening.smoothing, opening.pressureCurve);
    await flush();

    expect(callsTo("rust_studio_set")).toEqual([]);
  });
});
