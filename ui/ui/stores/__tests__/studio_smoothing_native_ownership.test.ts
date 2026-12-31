import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import {
  buildOpeningDraft,
  cloneDraft,
  withSmoothing,
} from "@/ui/hooks/useBrushStudioDraft";
import { applyStudioDraft } from "@/ui/stores/studio_draft_apply";
import type { BrushPreset } from "@/types/brush";
import { DEFAULT_STROKE_SMOOTHING_CONFIG } from "@/types/brush";
import { useBrushStore } from "@/ui/stores/brush_store";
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

function diskPreset(presetId: string): BrushPreset {
  return { ...shippedPresetFixture("studio_pen.kpp"), presetId, displayName: presetId };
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
      return { engineSupported: true, ignored: [], size: 7, opacity: 0.5, flow: 0.8, softness: 0.2, spacing: 0.3, dynamicsCurves: [] };
    }
    return undefined;
  });
});

describe("studio smoothing edits keep the native disk brush", () => {
  it("changing only smoothing and applying does not release the native brush", async () => {
    globalDrawingEngine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    invokeMock.mockClear();

    const opening = buildOpeningDraft(globalDrawingEngine.getActiveBrush()!);
    const edited = withSmoothing(cloneDraft(opening), {
      mode: "movingAverage",
      movingAverage: { enabled: true, windowMs: 200, velocityMultiplier: 1.5 },
    });
    applyStudioDraft(edited.preset, edited.smoothing, edited.pressureCurve);
    await flush();

    expect(callsTo("rust_brush_clear_dynamics")).toEqual([]);
    expect(callsTo("rust_resource_set_active_tip")).toEqual([]);
    expect(callsTo("rust_brush_load_preset")).toEqual([]);
    const config = callsTo("rust_brush_set_config").at(-1)?.config as Record<string, unknown> | undefined;
    expect(config).toBeDefined();
    expect(config).not.toHaveProperty("aspect_ratio");
    expect(config).not.toHaveProperty("angle_radians");
    expect(config).not.toHaveProperty("size_by_pressure");
    expect(config).not.toHaveProperty("opacity_by_pressure");
  });
});

describe("a disk preset load without curves", () => {
  it("a load result with no dynamicsCurves field does not reject", async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === "rust_brush_load_preset") {
        return { engineSupported: true, ignored: [], size: 7, opacity: 0.5, flow: 0.8, softness: 0.2, spacing: 0.3 };
      }
      return undefined;
    });
    globalDrawingEngine.setActiveBrush(diskPreset("no-curves.kpp"));
    await flush();
    expect(globalDrawingEngine.getActiveBrush()?.presetId).toBe("no-curves.kpp");
  });
});

describe("stabilizer toggles keep the native disk brush", () => {
  it("toggling the toolbar stabilizer does not release the native brush", async () => {
    globalDrawingEngine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    invokeMock.mockClear();

    useBrushStore.getState().setMovingAverageConfig({ enabled: true, windowMs: 120 });
    useBrushStore.getState().setPullStringConfig({ enabled: true });
    await flush();

    expect(callsTo("rust_brush_clear_dynamics")).toEqual([]);
    expect(callsTo("rust_resource_set_active_tip")).toEqual([]);
    expect(callsTo("rust_brush_load_preset")).toEqual([]);
  });
});

describe("picking a brush keeps the user's stabilizer", () => {
  it("a Krita-style preset with default smoothing gets the default stabilizer, not the previous brush's", async () => {
    globalDrawingEngine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    globalDrawingEngine.setMovingAverageConfig({ enabled: true, windowMs: 333, velocityMultiplier: 1.5 });

    globalDrawingEngine.setActiveBrush({
      ...shippedPresetFixture("studio_pen.kpp"),
      presetId: "other.kpp",
      smoothingConfig: { ...DEFAULT_STROKE_SMOOTHING_CONFIG },
    });

    expect(globalDrawingEngine.getMovingAverageConfig?.().enabled).toBe(false);
  });

  it("a preset with explicit saved smoothing applies it", () => {
    const saved = {
      ...DEFAULT_STROKE_SMOOTHING_CONFIG,
      mode: "movingAverage" as const,
      movingAverage: { enabled: true, windowMs: 77, velocityMultiplier: 1.5 },
    };
    globalDrawingEngine.setActiveBrush({ ...shippedPresetFixture("studio_pen.kpp"), presetId: "saved-custom", smoothingConfig: saved });

    expect(globalDrawingEngine.getMovingAverageConfig?.()).toMatchObject({ enabled: true, windowMs: 77 });
  });
});
