import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { buildOpeningDraft, cloneDraft } from "@/ui/hooks/useBrushStudioDraft";
import { applyStudioDraft } from "@/ui/stores/studio_draft_apply";
import type { BrushPreset } from "@/types/brush";
import { sessionCopyFixture, shippedPresetFixture } from "@/engine/brush/__fixtures__/shipped_presets";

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

describe("a disk brush's quick settings go through rust_studio_set", () => {
  it("a size change is sent to Rust, and an unchanged one is not", async () => {
    globalDrawingEngine.setActiveBrush(kppPreset());
    await flush();
    invokeMock.mockClear();

    globalDrawingEngine.setBrushSize(12);
    globalDrawingEngine.setBrushSize(12);
    await flush();

    expect(callsTo("rust_studio_set")).toEqual([
      { presetId: "ink.kpp", change: { field: "size", value: 12 } },
    ]);
  });

  it("applying Rust's values sends nothing back and writes no config", async () => {
    globalDrawingEngine.setActiveBrush(kppPreset());
    await flush();
    invokeMock.mockClear();

    globalDrawingEngine.applyNativeQuickValues({ size: 0.01, opacity: 0.25 });
    await flush();

    expect(globalDrawingEngine.getBrushSize()).toBe(0.01);
    expect(globalDrawingEngine.getActiveBrush()!.engineParameters).toMatchObject({ baseSizePx: 0.01, baseOpacity: 0.25 });
    expect(callsTo("rust_studio_set")).toEqual([]);
    expect(callsTo("rust_brush_set_config")).toEqual([]);
  });

  it("Studio Cancel sets the opening values again through rust_studio_set", async () => {
    globalDrawingEngine.setActiveBrush(kppPreset());
    await flush();
    const opening = buildOpeningDraft(globalDrawingEngine.getActiveBrush()!);
    const draft = cloneDraft(opening);
    draft.preset = { ...draft.preset, engineParameters: { ...(draft.preset.engineParameters as object), baseSizePx: 20 } } as BrushPreset;
    applyStudioDraft(draft.preset, draft.smoothing, draft.pressureCurve);
    await flush();
    invokeMock.mockClear();

    applyStudioDraft(opening.preset, opening.smoothing, opening.pressureCurve);
    await flush();

    expect(callsTo("rust_studio_set")).toEqual([
      { presetId: "ink.kpp", change: { field: "size", value: 7 } },
    ]);
  });

  it("a brush that is not a disk preset keeps the existing path and sends nothing to rust_studio_set", async () => {
    globalDrawingEngine.setActiveBrush(sessionCopyFixture("studio_pen.kpp", "session-pen"));
    await flush();
    invokeMock.mockClear();

    globalDrawingEngine.setBrushSize(15);
    globalDrawingEngine.setBrushOpacity(0.3);
    await flush();

    expect(callsTo("rust_studio_set")).toEqual([]);
  });
});
