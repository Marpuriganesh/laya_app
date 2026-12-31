import { describe, expect, it } from "vitest";
import { DrawingAppEngine } from "@/engine/drawing_app_engine";
import { DEFAULT_MOVING_AVERAGE_CONFIG, DEFAULT_STROKE_SMOOTHING_CONFIG, type StrokeSmoothingConfig } from "@/types/brush";
import type { BrushPreset } from "@/types/brush";
import { shippedPresets } from "@/engine/brush/__fixtures__/shipped_presets";

const [studioPen] = shippedPresets();
const brushA: BrushPreset = { ...studioPen, presetId: "a.kpp", smoothingConfig: { ...DEFAULT_STROKE_SMOOTHING_CONFIG } };
const brushB: BrushPreset = { ...studioPen, presetId: "b.kpp", smoothingConfig: { ...DEFAULT_STROKE_SMOOTHING_CONFIG } };

/** A fresh engine that records every stabilizer change into `saved`, like the library file does. */
function engineRecording(saved: Record<string, StrokeSmoothingConfig>): DrawingAppEngine {
  const engine = new DrawingAppEngine(16, 16);
  engine.setOnStabilizerChangedListener((presetId, config) => {
    if (config !== null) saved[presetId] = config;
  });
  return engine;
}

describe("stabilizer is kept per brush", () => {
  it("a change on A is restored when switching back to A and not applied to B", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(brushA);
    engine.setMovingAverageConfig({ enabled: true, windowMs: 333, velocityMultiplier: 1.5 });

    engine.setActiveBrush(brushB);
    expect(engine.getMovingAverageConfig()).toEqual(DEFAULT_MOVING_AVERAGE_CONFIG);

    engine.setActiveBrush(brushA);
    expect(engine.getMovingAverageConfig()).toMatchObject({ enabled: true, windowMs: 333 });
  });

  it("a change on A is restored after a restart when the saved record is loaded", () => {
    const saved: Record<string, StrokeSmoothingConfig> = {};
    const before = engineRecording(saved);
    before.setActiveBrush(brushA);
    before.setPullStringConfig({ enabled: true, maxStringLength: 50, velocityMultiplier: 1.5, catchUpSpeed: 0.35 } as never);

    const afterRestart = engineRecording({});
    afterRestart.setRememberedStabilizers(saved);
    afterRestart.setActiveBrush(brushA);
    expect(afterRestart.getPullStringConfig()).toMatchObject({ enabled: true, maxStringLength: 50 });

    afterRestart.setActiveBrush(brushB);
    expect(afterRestart.getPullStringConfig().enabled).toBe(false);
  });

  it("reports each change with the brush it belongs to", () => {
    const saved: Record<string, StrokeSmoothingConfig> = {};
    const engine = engineRecording(saved);
    engine.setActiveBrush(brushB);
    engine.setMovingAverageConfig({ enabled: true, windowMs: 90, velocityMultiplier: 1.5 });
    expect(Object.keys(saved)).toEqual(["b.kpp"]);
    expect(saved["b.kpp"].mode).toBe("movingAverage");
    expect(saved["b.kpp"].movingAverage).toMatchObject({ windowMs: 90 });
  });

  it("a brush with nothing remembered uses its own preset smoothing", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush({
      ...brushB,
      smoothingConfig: { ...DEFAULT_STROKE_SMOOTHING_CONFIG, mode: "movingAverage", movingAverage: { enabled: true, windowMs: 77, velocityMultiplier: 1.5 } },
    });
    expect(engine.getMovingAverageConfig()).toMatchObject({ enabled: true, windowMs: 77 });
  });

  it("a remembered stabilizer wins over the preset's own smoothing", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setRememberedStabilizers({
      "b.kpp": { ...DEFAULT_STROKE_SMOOTHING_CONFIG, mode: "movingAverage", movingAverage: { enabled: true, windowMs: 12, velocityMultiplier: 1.5 } },
    });
    engine.setActiveBrush({
      ...brushB,
      smoothingConfig: { ...DEFAULT_STROKE_SMOOTHING_CONFIG, mode: "movingAverage", movingAverage: { enabled: true, windowMs: 77, velocityMultiplier: 1.5 } },
    });
    expect(engine.getMovingAverageConfig()).toMatchObject({ windowMs: 12 });
  });

  it("a stabilizer set this session is not replaced by a later load of the saved record", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(brushA);
    engine.setMovingAverageConfig({ enabled: true, windowMs: 500, velocityMultiplier: 1.5 });
    engine.setRememberedStabilizers({
      "a.kpp": { ...DEFAULT_STROKE_SMOOTHING_CONFIG, mode: "none" },
    });
    expect(engine.getMovingAverageConfig()).toMatchObject({ enabled: true, windowMs: 500 });
  });

  it("changing the stabilizer does not change the active brush's native ownership state", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(brushA);
    const idBefore = engine.getActiveBrush()?.presetId;
    engine.setPullStringConfig({ enabled: true, maxStringLength: 40, velocityMultiplier: 1.5, catchUpSpeed: 0.35 } as never);
    expect(engine.getActiveBrush()?.presetId).toBe(idBefore);
  });
});
