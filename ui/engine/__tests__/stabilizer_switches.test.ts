import { describe, expect, it } from "vitest";
import { DrawingAppEngine } from "@/engine/drawing_app_engine";
import { buildOpeningDraft } from "@/ui/hooks/useBrushStudioDraft";
import {
  DEFAULT_MOVING_AVERAGE_CONFIG,
  DEFAULT_PULL_STRING_CONFIG,
  DEFAULT_STROKE_SMOOTHING_CONFIG,
  normalizeStabilizerConfig,
  type BrushPreset,
  type StrokeSmoothingConfig,
} from "@/types/brush";
import { shippedPresets } from "@/engine/brush/__fixtures__/shipped_presets";

const [studioPen] = shippedPresets();
const brushA: BrushPreset = { ...studioPen, presetId: "a.kpp", smoothingConfig: { ...DEFAULT_STROKE_SMOOTHING_CONFIG } };
const brushB: BrushPreset = { ...studioPen, presetId: "b.kpp", smoothingConfig: { ...DEFAULT_STROKE_SMOOTHING_CONFIG } };

/** What the app writes to disk or the library: a JSON copy, as the webview sends it. */
function throughJson(config: StrokeSmoothingConfig): StrokeSmoothingConfig {
  return JSON.parse(JSON.stringify(config));
}

/** Flags of the two stabilizers as the engine runs them. */
function runningFlags(engine: DrawingAppEngine): { movingAverage: boolean; pullString: boolean } {
  return { movingAverage: engine.getMovingAverageConfig().enabled, pullString: engine.getPullStringConfig().enabled };
}

/** A brush whose file holds `smoothing` as its own saved stabilizer. */
function brushWith(presetId: string, smoothing: StrokeSmoothingConfig): BrushPreset {
  return { ...brushA, presetId, smoothingConfig: smoothing };
}

describe("each combination of the two switches", () => {
  const cases = [
    { movingAverage: false, pullString: false, mode: "none" },
    { movingAverage: true, pullString: false, mode: "movingAverage" },
    { movingAverage: false, pullString: true, mode: "streamline" },
    { movingAverage: true, pullString: true, mode: "streamline" },
  ] as const;

  for (const { movingAverage, pullString, mode } of cases) {
    it(`moving average ${movingAverage ? "on" : "off"}, pull string ${pullString ? "on" : "off"}`, () => {
      const engine = new DrawingAppEngine(16, 16);
      engine.setActiveBrush(brushA);
      engine.setMovingAverageConfig({ ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: movingAverage });
      engine.setPullStringConfig({ ...DEFAULT_PULL_STRING_CONFIG, enabled: pullString });

      expect(runningFlags(engine)).toEqual({ movingAverage, pullString });
      expect(engine.getActiveBrush()?.smoothingConfig).toMatchObject({
        mode,
        independentSwitches: true,
        movingAverage: { enabled: movingAverage },
        pullString: { enabled: pullString },
      });
    });
  }

  it("turning one switch off leaves the other as it was", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(brushA);
    engine.setMovingAverageConfig({ ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: true });
    engine.setPullStringConfig({ ...DEFAULT_PULL_STRING_CONFIG, enabled: true });
    engine.setPullStringConfig({ ...DEFAULT_PULL_STRING_CONFIG, enabled: false });
    expect(runningFlags(engine)).toEqual({ movingAverage: true, pullString: false });
    expect(engine.getActiveBrush()?.smoothingConfig.mode).toBe("movingAverage");
  });
});

describe("both switches on survive save, reload and brush switches", () => {
  it("a saved record with both on restores both after a restart", () => {
    const saved: Record<string, StrokeSmoothingConfig> = {};
    const before = new DrawingAppEngine(16, 16);
    before.setOnStabilizerChangedListener((id, config) => {
      if (config) saved[id] = config;
    });
    before.setActiveBrush(brushA);
    before.setMovingAverageConfig({ ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: true, windowMs: 250 });
    before.setPullStringConfig({ ...DEFAULT_PULL_STRING_CONFIG, enabled: true });

    // A new engine is a restart: it only knows what was written to the record.
    const afterRestart = new DrawingAppEngine(16, 16);
    afterRestart.setRememberedStabilizers({ "a.kpp": throughJson(saved["a.kpp"]) });
    afterRestart.setActiveBrush(brushA);
    expect(runningFlags(afterRestart)).toEqual({ movingAverage: true, pullString: true });
    expect(afterRestart.getMovingAverageConfig().windowMs).toBe(250);
  });

  it("switching to another brush and back keeps both on for the first brush only", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(brushA);
    engine.setMovingAverageConfig({ ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: true });
    engine.setPullStringConfig({ ...DEFAULT_PULL_STRING_CONFIG, enabled: true });

    engine.setActiveBrush(brushB);
    expect(runningFlags(engine)).toEqual({ movingAverage: false, pullString: false });

    engine.setActiveBrush(brushA);
    expect(runningFlags(engine)).toEqual({ movingAverage: true, pullString: true });
  });

  it("a studio draft with both on reopens with both on", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(brushA);
    engine.setMovingAverageConfig({ ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: true });
    engine.setPullStringConfig({ ...DEFAULT_PULL_STRING_CONFIG, enabled: true });
    const savedBrush: BrushPreset = JSON.parse(JSON.stringify(engine.getActiveBrush()));
    const reopened = buildOpeningDraft(savedBrush);
    expect(reopened.smoothing.movingAverage?.enabled).toBe(true);
    expect(reopened.smoothing.pullString?.enabled).toBe(true);
  });
});

describe("legacy data loads as one stabilizer, as it did before", () => {
  const base = DEFAULT_STROKE_SMOOTHING_CONFIG;
  const onMovingAverage = { ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: true };
  const onPullString = { ...DEFAULT_PULL_STRING_CONFIG, enabled: true };

  const legacyCases: Array<{ label: string; config: StrokeSmoothingConfig; expected: { movingAverage: boolean; pullString: boolean } }> = [
    {
      label: "mode movingAverage with a stale pull string flag on",
      config: { ...base, mode: "movingAverage", movingAverage: onMovingAverage, pullString: onPullString },
      expected: { movingAverage: true, pullString: false },
    },
    {
      label: "mode streamline with a stale moving average flag on",
      config: { ...base, mode: "streamline", movingAverage: onMovingAverage, pullString: onPullString },
      expected: { movingAverage: false, pullString: true },
    },
    {
      label: "mode streamline with no moving average block",
      config: { ...base, mode: "streamline", movingAverage: undefined, pullString: onPullString },
      expected: { movingAverage: false, pullString: true },
    },
    {
      label: "mode none with both flags on",
      config: { ...base, mode: "none", movingAverage: onMovingAverage, pullString: onPullString },
      expected: { movingAverage: false, pullString: false },
    },
    {
      label: "mode movingAverage with no stabilizer blocks at all",
      config: { ...base, mode: "movingAverage", movingAverage: undefined, pullString: undefined },
      expected: { movingAverage: true, pullString: false },
    },
    {
      label: "mode predictiveBezier runs neither stabilizer",
      config: { ...base, mode: "predictiveBezier", movingAverage: onMovingAverage, pullString: onPullString },
      expected: { movingAverage: false, pullString: false },
    },
  ];

  for (const { label, config, expected } of legacyCases) {
    it(`${label}: the engine runs ${JSON.stringify(expected)}`, () => {
      const engine = new DrawingAppEngine(16, 16);
      engine.setActiveBrush(brushWith("legacy.kpp", config));
      expect(runningFlags(engine)).toEqual(expected);
    });

    it(`${label}: a remembered legacy record runs the same`, () => {
      const engine = new DrawingAppEngine(16, 16);
      engine.setRememberedStabilizers({ "legacy.kpp": throughJson(config) });
      engine.setActiveBrush(brushWith("legacy.kpp", base));
      expect(runningFlags(engine)).toEqual(expected);
    });

    it(`${label}: the studio opens showing what runs`, () => {
      const opened = buildOpeningDraft(brushWith("legacy.kpp", config));
      expect({
        movingAverage: opened.smoothing.movingAverage?.enabled,
        pullString: opened.smoothing.pullString?.enabled,
      }).toEqual(expected);
    });
  }

  it("a legacy config is marked as written by independent switches once normalized", () => {
    const legacy = legacyCases[0].config;
    expect(legacy.independentSwitches).toBeUndefined();
    const normalized = normalizeStabilizerConfig(legacy);
    expect(normalized.independentSwitches).toBe(true);
    expect(normalizeStabilizerConfig(normalized)).toEqual(normalized);
  });

  it("a new config with both on is not mistaken for legacy data", () => {
    const written = normalizeStabilizerConfig({
      ...base,
      mode: "none",
      independentSwitches: true,
      movingAverage: onMovingAverage,
      pullString: onPullString,
    });
    expect(written).toMatchObject({ mode: "streamline", movingAverage: { enabled: true }, pullString: { enabled: true } });
  });
});
