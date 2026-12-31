import { describe, expect, it } from "vitest";
import { DrawingAppEngine } from "@/engine/drawing_app_engine";
import { shippedPresets, sessionCopyFixture } from "@/engine/brush/__fixtures__/shipped_presets";
import { createBrushPresetStore, migrateRetiredBrushId } from "@/ui/stores/brush_preset_store";
import { useBrushStore } from "@/ui/stores/brush_store";
import type { PresetRepository } from "@/engine/brush/preset_repository";

describe("brushes come from the library, not from TS built-ins", () => {
  it("a new engine has no brush and an empty list until the library loads", () => {
    const engine = new DrawingAppEngine(16, 16);
    expect(engine.getActiveBrush()).toBeNull();
    expect(engine.getLoadedPresets()).toEqual([]);
  });

  it("the library's brushes are listed once each, with Studio Pen active", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.useSavedPresets(shippedPresets(), "studio_pen.kpp");
    const ids = engine.getLoadedPresets().map((p) => p.presetId);
    expect(ids).toEqual(["studio_pen.kpp", "technical_pencil.kpp", "calligraphy_pen.kpp", "soft_airbrush.kpp"]);
    expect(engine.getActiveBrush()?.displayName).toBe("Studio Pen");
  });

  it("a session copy of a library brush is replaced by the file, not listed twice", () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.addPreset(sessionCopyFixture("studio_pen.kpp", "studio_pen.kpp"));
    engine.addPreset(sessionCopyFixture("soft_airbrush.kpp", "session-air"));
    engine.useSavedPresets(shippedPresets(), "studio_pen.kpp");
    const ids = engine.getLoadedPresets().map((p) => p.presetId);
    expect(ids.filter((id) => id === "studio_pen.kpp")).toHaveLength(1);
    expect(ids).toContain("session-air");
    expect(new Set(ids).size).toBe(ids.length);
  });

  it("the launch brush id is the Studio Pen file", () => {
    expect(useBrushStore.getState().activePresetId).toBe("studio_pen.kpp");
  });
});

describe("retired built-in ids", () => {
  it("maps each old built-in id to its shipped file and leaves other ids alone", () => {
    expect(migrateRetiredBrushId("default-studio-pen")).toBe("studio_pen.kpp");
    expect(migrateRetiredBrushId("default-technical-pencil")).toBe("technical_pencil.kpp");
    expect(migrateRetiredBrushId("default-calligraphy-pen")).toBe("calligraphy_pen.kpp");
    expect(migrateRetiredBrushId("default-soft-airbrush")).toBe("soft_airbrush.kpp");
    expect(migrateRetiredBrushId("ink.kpp")).toBe("ink.kpp");
    expect(migrateRetiredBrushId("default-unknown")).toBe("default-unknown");
  });

  it("selecting an old id in the preset store selects the shipped file", async () => {
    const files = Object.fromEntries(shippedPresets().map((p) => [p.presetId, p]));
    const repository: PresetRepository = {
      list: async () => ({ presets: Object.values(files), warnings: {} }),
      overwrite: async () => {},
      saveNew: async () => "x.kpp",
      delete: async () => {},
    };
    const store = createBrushPresetStore(repository);
    await store.getState().load();
    store.getState().select("default-studio-pen");
    expect(store.getState().activePresetId).toBe("studio_pen.kpp");
  });
});
