import { describe, expect, it, beforeEach, afterEach, vi } from "vitest";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";

import { buildOpeningDraft, withSmoothing } from "@/ui/hooks/useBrushStudioDraft";
import { applyStudioDraft } from "@/ui/stores/studio_draft_apply";
import { DEFAULT_MOVING_AVERAGE_CONFIG, DEFAULT_PULL_STRING_CONFIG, normalizeStabilizerConfig, type BrushPreset, type StrokeSmoothingConfig } from "@/types/brush";
import { shippedPresets } from "@/engine/brush/__fixtures__/shipped_presets";

const STREAMLINE: StrokeSmoothingConfig = {
  ...shippedPresets()[0].smoothingConfig,
  mode: "streamline",
  movingAverage: { ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: false, windowMs: 180, velocityMultiplier: 4 },
  pullString: {
    ...DEFAULT_PULL_STRING_CONFIG,
    enabled: true,
    maxStringLength: 55,
    velocityMultiplier: 2.5,
    catchUpSpeed: 0.6,
    baseDeadzone: 3,
    connectToTipOnRelease: true,
    pressureSmoothing: 0.5,
    weight: 0.3,
  },
};

const MOVING_AVERAGE: StrokeSmoothingConfig = {
  ...STREAMLINE,
  mode: "movingAverage",
  movingAverage: { ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: true, windowMs: 240, velocityMultiplier: 6, weight: 0.4 },
  pullString: { ...DEFAULT_PULL_STRING_CONFIG, enabled: false, maxStringLength: 70, pressureSmoothing: 0.2 },
};

/** One brush as the engine holds it: a shipped preset, or a .kpp file (presetId ends in .kpp). */
function shipped(): BrushPreset {
  return shippedPresets()[0];
}
function kppFile(): BrushPreset {
  return { ...shippedPresets()[0], presetId: "ink.kpp", displayName: "Ink" };
}

/** Opens the studio on the engine's active brush, edits the stabilizer, presses Done (apply only), then reopens. */
function editAndReopen(stabilizer: StrokeSmoothingConfig) {
  const opened = buildOpeningDraft(globalDrawingEngine.getActiveBrush()!);
  const edited = withSmoothing(opened, stabilizer);
  applyStudioDraft(edited.preset, edited.smoothing, edited.pressureCurve);
  return buildOpeningDraft(globalDrawingEngine.getActiveBrush()!);
}

describe("stabilizer survives Done and reopen", () => {
  let persisted: Record<string, StrokeSmoothingConfig | null>;
  beforeEach(() => {
    persisted = {};
    globalDrawingEngine.setOnStabilizerChangedListener((id, config) => void (persisted[id] = config));
  });
  afterEach(() => {
    globalDrawingEngine.setOnStabilizerChangedListener(null);
    vi.restoreAllMocks();
  });

  for (const [label, brush] of [["shipped brush", shipped], ["kpp brush", kppFile]] as const) {
    for (const [mode, stabilizer] of [["streamline", STREAMLINE], ["movingAverage", MOVING_AVERAGE]] as const) {
      it(`keeps every ${mode} field for a ${label}`, () => {
        globalDrawingEngine.setActiveBrush(brush());
        const reopened = editAndReopen(stabilizer);
        expect(reopened.smoothing.mode).toBe(stabilizer.mode);
        expect(reopened.smoothing.pullString).toEqual(stabilizer.pullString);
        expect(reopened.smoothing.movingAverage).toEqual(stabilizer.movingAverage);
      });

      it(`remembers the ${mode} stabilizer of a ${label} for the library`, () => {
        globalDrawingEngine.setActiveBrush(brush());
        editAndReopen(stabilizer);
        const id = globalDrawingEngine.getActiveBrush()!.presetId;
        expect(persisted[id]?.pullString).toEqual(stabilizer.pullString);
        expect(persisted[id]?.movingAverage).toEqual(stabilizer.movingAverage);
      });
    }
  }

  it("a fresh session (restart) reopens with the stabilizer the library kept", async () => {
    globalDrawingEngine.setActiveBrush(kppFile());
    editAndReopen(STREAMLINE);
    const library = { ...persisted };
    globalDrawingEngine.setOnStabilizerChangedListener(null);
    vi.resetModules();
    const fresh = (await import("@/engine/drawing_engine_instance")).globalDrawingEngine;
    const { buildOpeningDraft: openFresh } = await import("@/ui/hooks/useBrushStudioDraft");
    const { DEFAULT_STROKE_SMOOTHING_CONFIG } = await import("@/types/brush");
    const fileBrush = { ...kppFile(), smoothingConfig: DEFAULT_STROKE_SMOOTHING_CONFIG };
    fresh.useSavedPresets([fileBrush], "ink.kpp");
    fresh.setRememberedStabilizers(library as Record<string, StrokeSmoothingConfig>);
    const reopened = openFresh(fresh.getActiveBrush()!);
    expect(reopened.smoothing.mode).toBe("streamline");
    expect(reopened.smoothing.pullString).toEqual(STREAMLINE.pullString);
  });
});

describe("pressure smoothing defaults to 0", () => {
  it("is 0 in the shared defaults; the shipped files state their own value (0.35)", () => {
    expect(DEFAULT_PULL_STRING_CONFIG.pressureSmoothing).toBe(0);
    for (const preset of shippedPresets()) {
      expect(preset.smoothingConfig.pullString?.pressureSmoothing).toBe(0.35);
    }
  });

  it("turns legacy default values stored in a stabilizer into 0, and keeps user values", () => {
    const stored = (pressureSmoothing: number | undefined): StrokeSmoothingConfig => ({
      ...STREAMLINE,
      pullString: { ...STREAMLINE.pullString!, pressureSmoothing: pressureSmoothing as number },
    });
    expect(normalizeStabilizerConfig(stored(0.35)).pullString?.pressureSmoothing).toBe(0);
    expect(normalizeStabilizerConfig(stored(0.18)).pullString?.pressureSmoothing).toBe(0);
    expect(normalizeStabilizerConfig(stored(undefined)).pullString?.pressureSmoothing).toBe(0);
    expect(normalizeStabilizerConfig(stored(0.5)).pullString?.pressureSmoothing).toBe(0.5);
    expect(normalizeStabilizerConfig(stored(0)).pullString?.pressureSmoothing).toBe(0);
  });
});
