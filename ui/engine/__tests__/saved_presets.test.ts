import { describe, expect, it } from "vitest";
import { DrawingAppEngine } from "@/engine/drawing_app_engine";
import { globalRustBrushBridge } from "@/engine/brush/rust_brush_bridge";
import { shippedPresets } from "@/engine/brush/__fixtures__/shipped_presets";

const [studioPen, , airbrush] = shippedPresets();
const saved = [
  { ...studioPen, presetId: "studio_pen.kpp" },
  { ...airbrush, presetId: "soft_airbrush.kpp" },
];

describe("useSavedPresets", () => {
  it("replaces the built-ins and activates the requested brush", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.useSavedPresets(saved, "soft_airbrush.kpp");
    expect(engine.getLoadedPresets().map((p) => p.presetId)).toEqual(["studio_pen.kpp", "soft_airbrush.kpp"]);
    expect(engine.getActiveBrush()?.presetId).toBe("soft_airbrush.kpp");
  });

  it("keeps presets added during the session", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.addPreset({ ...studioPen, presetId: "custom-1" });
    engine.useSavedPresets(saved, "missing.kpp");
    expect(engine.getLoadedPresets().map((p) => p.presetId)).toContain("custom-1");
    expect(engine.getActiveBrush()?.presetId).toBe("studio_pen.kpp");
  });

  it("does not list a disk brush twice when saved presets are reloaded", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.useSavedPresets(saved, "studio_pen.kpp");
    engine.useSavedPresets([...saved, { ...studioPen, presetId: "new.kpp" }], "studio_pen.kpp");
    const ids = engine.getLoadedPresets().map((p) => p.presetId);
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids).toEqual(["studio_pen.kpp", "soft_airbrush.kpp", "new.kpp"]);
  });

  it("keeps the built-ins when nothing was saved", () => {
    const engine = new DrawingAppEngine(16, 16);
    const before = engine.getLoadedPresets().length;
    engine.useSavedPresets([], "studio_pen.kpp");
    expect(engine.getLoadedPresets()).toHaveLength(before);
  });
});

describe("saved preset listing", () => {
  it("lists saved presets without activating one when no id is given", () => {
    const engine = new DrawingAppEngine(16, 16);
    const activeBefore = engine.getActiveBrush()?.presetId;
    engine.useSavedPresets(saved, null);
    expect(engine.getLoadedPresets()).toHaveLength(2);
    expect(engine.getActiveBrush()?.presetId).toBe(activeBefore);
  });

  it("does not reach the native engine while muted", async () => {
    let duringMute: Promise<boolean> | undefined;
    globalRustBrushBridge.runMuted(() => {
      duringMute = globalRustBrushBridge.checkAvailability();
    });
    await expect(duringMute).resolves.toBe(false);
  });
});
