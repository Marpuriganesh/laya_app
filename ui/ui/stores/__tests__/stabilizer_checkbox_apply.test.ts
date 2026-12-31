import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { buildOpeningDraft, withSmoothing, type StudioDraft } from "@/ui/hooks/useBrushStudioDraft";
import { applyStudioDraft } from "@/ui/stores/studio_draft_apply";
import type { BrushPreset } from "@/types/brush";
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

/** The payload the Inspector's checkbox sends: `{ pullString: { ...pullString, enabled } }` / same for movingAverage. */
function pullStringCheckbox(draft: StudioDraft, checked: boolean): StudioDraft {
  return withSmoothing(draft, { pullString: { ...draft.smoothing.pullString!, enabled: checked } });
}
function movingAverageCheckbox(draft: StudioDraft, checked: boolean): StudioDraft {
  return withSmoothing(draft, { movingAverage: { ...draft.smoothing.movingAverage!, enabled: checked } });
}

/** Applies the draft as Done does, then reopens it from the brush the engine now holds. */
async function applyAndReopen(draft: StudioDraft): Promise<StudioDraft> {
  applyStudioDraft(draft.preset, draft.smoothing, draft.pressureCurve);
  await flush();
  const live = globalDrawingEngine.getActiveBrush()!;
  return buildOpeningDraft(live);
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
  // The shared engine keeps each brush's edits and remembered stabilizer across tests: reset to the file copy.
  const pen = { ...shippedPresetFixture("studio_pen.kpp"), presetId: "pen", displayName: "pen" } as BrushPreset;
  globalDrawingEngine.setRememberedStabilizer("pen", null);
  globalDrawingEngine.replacePreset(pen);
  globalDrawingEngine.setActiveBrush(pen);
});

describe("stabilizer checkboxes survive Done and reopen", () => {
  it("ticking Streamline sets mode and is sent to rust, not undone", async () => {
    const opening = buildOpeningDraft(globalDrawingEngine.getActiveBrush()!);
    // The studio pen opens with Moving Average on, and ticking Streamline leaves it on.
    expect(opening.smoothing.movingAverage?.enabled).toBe(true);
    const edited = pullStringCheckbox(opening, true);
    expect(edited.smoothing.mode).toBe("streamline");
    expect(edited.smoothing.movingAverage?.enabled).toBe(true);

    const reopened = await applyAndReopen(edited);
    expect(reopened.smoothing.mode).toBe("streamline");
    expect(reopened.smoothing.pullString?.enabled).toBe(true);
    expect(reopened.smoothing.movingAverage?.enabled).toBe(true);

    expect(callsTo("rust_brush_set_pull_string_config").at(-1)?.enabled).toBe(true);
    expect(callsTo("rust_brush_set_moving_average_config").at(-1)?.enabled).toBe(true);
  });

  it("unticking the active stabilizer sets mode none and is sent as disabled", async () => {
    const opening = buildOpeningDraft(globalDrawingEngine.getActiveBrush()!);
    const onMode = movingAverageCheckbox(opening, true);
    const off = movingAverageCheckbox(onMode, false);
    expect(off.smoothing.mode).toBe("none");

    const reopened = await applyAndReopen(off);
    expect(reopened.smoothing.mode).toBe("none");
    expect(reopened.smoothing.movingAverage?.enabled).toBe(false);
    expect(callsTo("rust_brush_set_moving_average_config").at(-1)?.enabled).toBe(false);
  });

  it("ticking Streamline while Moving Average is on keeps both on, and both reach rust", async () => {
    const opening = buildOpeningDraft(globalDrawingEngine.getActiveBrush()!);
    const edited = pullStringCheckbox(movingAverageCheckbox(opening, true), true);
    expect(edited.smoothing.movingAverage?.enabled).toBe(true);
    expect(edited.smoothing.pullString?.enabled).toBe(true);

    const reopened = await applyAndReopen(edited);
    expect(reopened.smoothing.mode).toBe("streamline");
    expect(reopened.smoothing.movingAverage?.enabled).toBe(true);
    expect(reopened.smoothing.pullString?.enabled).toBe(true);

    expect(callsTo("rust_brush_set_pull_string_config").at(-1)?.enabled).toBe(true);
    expect(callsTo("rust_brush_set_moving_average_config").at(-1)?.enabled).toBe(true);
  });

  it("unticking an inactive stabilizer leaves the other one on", () => {
    const opening = buildOpeningDraft(globalDrawingEngine.getActiveBrush()!);
    const streamline = pullStringCheckbox(opening, true);
    const result = movingAverageCheckbox(streamline, false);
    expect(result.smoothing.mode).toBe("streamline");
    expect(result.smoothing.pullString?.enabled).toBe(true);
    expect(result.smoothing.movingAverage?.enabled).toBe(false);
  });

});
