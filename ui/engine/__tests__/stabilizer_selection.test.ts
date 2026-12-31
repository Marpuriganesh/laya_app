import { describe, expect, it } from "vitest";
import { DrawingAppEngine } from "@/engine/drawing_app_engine";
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

/** A stored entry as seen in the bug: mode streamline, but both flags on. */
const inconsistentEntry: StrokeSmoothingConfig = {
  ...DEFAULT_STROKE_SMOOTHING_CONFIG,
  mode: "streamline",
  movingAverage: { ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: true },
  pullString: { ...DEFAULT_PULL_STRING_CONFIG, enabled: true },
};

describe("normalizeStabilizerConfig", () => {
  it("enables only the selected mode", () => {
    const normalized = normalizeStabilizerConfig(inconsistentEntry);
    expect(normalized.movingAverage?.enabled).toBe(false);
    expect(normalized.pullString?.enabled).toBe(true);
    expect(normalizeStabilizerConfig({ ...inconsistentEntry, mode: "none" })).toMatchObject({
      movingAverage: { enabled: false },
      pullString: { enabled: false },
    });
  });
});

describe("the engine runs each stabilizer on its own switch", () => {
  it("enabling moving average keeps pull string on, and both run together", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(brushA);
    engine.setPullStringConfig({ ...DEFAULT_PULL_STRING_CONFIG, enabled: true });
    engine.setMovingAverageConfig({ ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: true });
    expect(engine.getMovingAverageConfig().enabled).toBe(true);
    expect(engine.getPullStringConfig().enabled).toBe(true);
    expect(engine.getActiveBrush()?.smoothingConfig.mode).toBe("streamline");
  });

  it("a legacy stored entry with both flags on still runs one stabilizer", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setRememberedStabilizers({ "a.kpp": inconsistentEntry });
    engine.setActiveBrush(brushA);
    expect(engine.getMovingAverageConfig().enabled).toBe(false);
    expect(engine.getPullStringConfig().enabled).toBe(true);
  });

  it("forgetting a remembered stabilizer returns the brush to its file and tells the listener", () => {
    const saved: Record<string, StrokeSmoothingConfig | null> = {};
    const engine = new DrawingAppEngine(16, 16);
    engine.setOnStabilizerChangedListener((id, config) => {
      saved[id] = config;
    });
    engine.setActiveBrush(brushA);
    engine.setMovingAverageConfig({ ...DEFAULT_MOVING_AVERAGE_CONFIG, enabled: true, windowMs: 333 });
    expect(saved["a.kpp"]).not.toBeNull();

    engine.setRememberedStabilizer("a.kpp", null);
    expect(saved["a.kpp"]).toBeNull();
    // The file's copy (default smoothing) is what the brush runs again.
    engine.replacePreset(brushA);
    expect(engine.getMovingAverageConfig()).toEqual(DEFAULT_MOVING_AVERAGE_CONFIG);
  });
});
