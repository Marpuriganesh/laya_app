import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { BrushPreset, PixelBrushParameters } from "@/types/brush";
import { DrawingAppEngine } from "@/engine/drawing_app_engine";
import { globalRustBrushBridge, type BrushPresetLoadResult } from "@/engine/brush/rust_brush_bridge";
import { sessionCopyFixture, shippedPresetFixture } from "@/engine/brush/__fixtures__/shipped_presets";

const invokeMock = vi.hoisted(() => vi.fn());

type LoadResponder = (presetId: string) => Promise<BrushPresetLoadResult | null>;

let respondToLoad: LoadResponder;

function loadResult(overrides: Partial<BrushPresetLoadResult> = {}): BrushPresetLoadResult {
  return { engineSupported: true, ignored: [], size: 7, opacity: 0.5, flow: 0.8, softness: 0.2, spacing: 0.3, dynamicsCurves: [], ...overrides };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

/**
 * Lets queued work run: the bridge's first availability check imports the Tauri module, which takes
 * several macrotasks, so one tick is not enough.
 */
async function flush(): Promise<void> {
  for (let tick = 0; tick < 10; tick++) {
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  }
}

function pixelParams(preset: BrushPreset): PixelBrushParameters {
  if (preset.engineParameters.engineId !== "pixelbrush") throw new Error("expected a pixel brush");
  return preset.engineParameters;
}

function activeParams(engine: DrawingAppEngine): PixelBrushParameters {
  const active = engine.getActiveBrush();
  if (!active) throw new Error("no active brush");
  return pixelParams(active);
}

function diskPreset(presetId: string): BrushPreset {
  return { ...shippedPresetFixture("studio_pen.kpp"), presetId, displayName: presetId };
}

/** Arguments as Tauri sends them: JSON, so `undefined` fields are absent. */
function callsTo(command: string): Array<Record<string, unknown>> {
  return invokeMock.mock.calls
    .filter(([name]) => name === command)
    .map(([, args]) => JSON.parse(JSON.stringify(args ?? {})) as Record<string, unknown>);
}

function lastConfigSent(): Record<string, unknown> {
  const configs = callsTo("rust_brush_set_config");
  expect(configs.length).toBeGreaterThan(0);
  return configs[configs.length - 1].config as Record<string, unknown>;
}

beforeAll(() => {
  // The bridge looks for Tauri's internals on `window`. Node has no window, so this stands in for the app.
  // Tauri's own `invoke` forwards to `__TAURI_INTERNALS__.invoke`, so the mock sees every command.
  vi.stubGlobal("window", {
    __TAURI_INTERNALS__: { invoke: (command: string, args?: unknown) => invokeMock(command, args) },
  });
});

afterAll(() => {
  vi.unstubAllGlobals();
});

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (command: string, args?: { presetId?: string }) => {
    if (command === "rust_brush_load_preset") return respondToLoad(args?.presetId ?? "");
    return undefined;
  });
  respondToLoad = async () => loadResult();
});

describe("disk preset loads through the native loader", () => {
  it("asks Rust for the preset and sends no tip, pressure or texture writes from TS", async () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();

    expect(callsTo("rust_brush_load_preset")).toEqual([{ presetId: "ink.kpp" }]);
    for (const config of callsTo("rust_brush_set_config").map((args) => args.config as Record<string, unknown>)) {
      expect(config).not.toHaveProperty("aspect_ratio");
      expect(config).not.toHaveProperty("angle_radians");
      expect(config).not.toHaveProperty("size_by_pressure");
      expect(config).not.toHaveProperty("opacity_by_pressure");
    }
    expect(callsTo("rust_resource_set_active_tip")).toEqual([]);
    expect(callsTo("rust_resource_set_active_pattern")).toEqual([]);
  });

  it("adopts the size, opacity, flow, softness and spacing the engine now holds", async () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();

    expect(activeParams(engine).baseSizePx).toBe(7);
    expect(engine.getBrushSize()).toBe(7);
    expect(engine.getBrushSoftness()).toBe(0.2);
    expect(engine.getBrushSpacing()).toBe(0.3);
    // A disk preset's size, opacity, flow and spacing stay in the native engine: the config does not send them.
    const config = lastConfigSent();
    expect(config).toMatchObject({ softness: 0.2 });
    expect(config).not.toHaveProperty("diameter");
    expect(config).not.toHaveProperty("opacity");
    expect(config).not.toHaveProperty("flow");
    expect(config).not.toHaveProperty("spacing");
  });

  it("keeps the loaded tip and dynamics when the size slider moves", async () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    invokeMock.mockClear();

    engine.setBrushSize(12);
    await flush();

    const config = lastConfigSent();
    expect(config).not.toHaveProperty("diameter");
    expect(config).not.toHaveProperty("aspect_ratio");
    expect(config).not.toHaveProperty("size_by_pressure");
    expect(callsTo("rust_resource_set_active_tip")).toEqual([]);
    expect(callsTo("rust_brush_clear_dynamics")).toEqual([]);
  });

  it("an unchanged studio Done keeps the native brush", async () => {
    const engine = new DrawingAppEngine(16, 16);
    const preset = diskPreset("ink.kpp");
    engine.setActiveBrush(preset);
    await flush();
    invokeMock.mockClear();

    engine.updateActivePreset({ brushTip: pixelParams(preset).brushTip, sizeDynamics: pixelParams(preset).sizeDynamics });
    await flush();

    expect(callsTo("rust_brush_clear_dynamics")).toEqual([]);
    expect(lastConfigSent()).not.toHaveProperty("aspect_ratio");
  });

  it("a tip edit hands the brush back to the TS sync and clears native dynamics once", async () => {
    const engine = new DrawingAppEngine(16, 16);
    const preset = diskPreset("ink.kpp");
    engine.setActiveBrush(preset);
    await flush();
    invokeMock.mockClear();

    const tip = pixelParams(preset).brushTip;
    if (tip.tipType !== "generated") throw new Error("expected a generated tip");
    engine.updateActivePreset({ brushTip: { ...tip, aspectRatio: 0.5 } });
    await flush();

    expect(callsTo("rust_brush_clear_dynamics")).toHaveLength(1);
    expect(lastConfigSent()).toMatchObject({ aspect_ratio: 0.5 });
  });

  it("picking a session copy after a disk preset clears native dynamics and restores its tip", async () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    invokeMock.mockClear();

    engine.setActiveBrush(sessionCopyFixture("calligraphy_pen.kpp", "session-calligraphy"));
    await flush();

    expect(callsTo("rust_brush_clear_dynamics")).toHaveLength(1);
    expect(lastConfigSent()).toMatchObject({ aspect_ratio: 0.6 });
    expect(callsTo("rust_resource_set_active_tip")).toEqual([{ tipId: null, tip_id: null, scale: 1, angleRadians: 0, angle_radians: 0 }]);
    expect(callsTo("rust_brush_load_preset")).toHaveLength(0);
  });

  it("unsupported engine keeps the TS brush path and reports nothing as loaded", async () => {
    respondToLoad = async () => loadResult({ engineSupported: false, ignored: ["engine colorsmudge is not supported"] });
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("smudge.kpp"));
    await flush();

    expect(lastConfigSent()).toMatchObject({ aspect_ratio: 1, angle_radians: 0, size_by_pressure: true });
    expect(callsTo("rust_brush_clear_dynamics").length).toBeGreaterThan(0);
    expect(activeParams(engine).baseSizePx).toBe(24);
  });

  it("a failed load falls back to the TS brush path", async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === "rust_brush_load_preset") throw new Error("boom");
      return undefined;
    });
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("broken.kpp"));
    await flush();

    expect(lastConfigSent()).toMatchObject({ size_by_pressure: true });
    expect(engine.getActiveBrush()?.presetId).toBe("broken.kpp");
  });

  it("picking A then B quickly ends on B, even when A's answer arrives last", async () => {
    const pendingA = deferred<BrushPresetLoadResult | null>();
    const pendingB = deferred<BrushPresetLoadResult | null>();
    respondToLoad = (presetId) => (presetId === "a.kpp" ? pendingA.promise : pendingB.promise);
    const engine = new DrawingAppEngine(16, 16);

    engine.setActiveBrush(diskPreset("a.kpp"));
    await flush();
    engine.setActiveBrush(diskPreset("b.kpp"));
    await flush();
    // B waits for A's call to finish, so only one native load is in flight at a time.
    expect(callsTo("rust_brush_load_preset").map((args) => args.presetId)).toEqual(["a.kpp"]);

    pendingA.resolve(loadResult({ size: 3 }));
    await flush();
    expect(callsTo("rust_brush_load_preset").map((args) => args.presetId)).toEqual(["a.kpp", "b.kpp"]);

    pendingB.resolve(loadResult({ size: 9 }));
    await flush();
    expect(engine.getActiveBrush()?.presetId).toBe("b.kpp");
    expect(engine.getBrushSize()).toBe(9);
  });

  it("a quick A then B never sends A's load when A had not started", async () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("a.kpp"));
    engine.setActiveBrush(diskPreset("b.kpp"));
    await flush();

    expect(callsTo("rust_brush_load_preset").map((args) => args.presetId)).toEqual(["b.kpp"]);
    expect(engine.getBrushSize()).toBe(7);
  });

  it("a load that finishes after a session copy was picked restores the session copy in Rust", async () => {
    const pending = deferred<BrushPresetLoadResult | null>();
    respondToLoad = () => pending.promise;
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("a.kpp"));
    await flush();
    engine.setActiveBrush(sessionCopyFixture("calligraphy_pen.kpp", "session-calligraphy"));
    await flush();
    invokeMock.mockClear();

    pending.resolve(loadResult({ size: 3 }));
    await flush();

    expect(callsTo("rust_brush_clear_dynamics")).toHaveLength(1);
    expect(lastConfigSent()).toMatchObject({ aspect_ratio: 0.6, angle_radians: 0.785 });
    expect(engine.getActiveBrush()?.presetId).toBe("session-calligraphy");
    expect(engine.getBrushSize()).toBe(28);
  });

  it("a muted window does not load a disk preset into the shared native engine", async () => {
    const engine = new DrawingAppEngine(16, 16);
    globalRustBrushBridge.runMuted(() => engine.setActiveBrush(diskPreset("ink.kpp")));
    await flush();

    expect(callsTo("rust_brush_load_preset")).toEqual([]);
    expect(callsTo("rust_brush_set_config")).toEqual([]);
  });

  it("a session copy with no file keeps the TS path and never calls the loader", async () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(sessionCopyFixture("studio_pen.kpp", "session-pen"));
    await flush();

    expect(callsTo("rust_brush_load_preset")).toEqual([]);
    expect(lastConfigSent()).toMatchObject({ size_by_pressure: true });
  });
});

describe("unsupported engines block native painting until the eraser or a supported brush", () => {
  /** The paint-block commands sent so far, in order. */
  function paintBlocks(): boolean[] {
    return callsTo("rust_brush_set_paint_blocked").map((args) => args.blocked as boolean);
  }

  function unsupportedPreset(presetId: string): BrushPreset {
    return { ...diskPreset(presetId), engineSupported: false };
  }

  it("picking an unsupported brush blocks painting, and a supported brush lifts it", async () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(unsupportedPreset("smudge.kpp"));
    await flush();
    expect(paintBlocks()).toEqual([true]);

    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    expect(paintBlocks()).toEqual([true, false]);
  });

  it("the eraser lifts the block, and the brush tool puts it back", async () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(unsupportedPreset("smudge.kpp"));
    engine.setBlendMode("erase");
    engine.setBlendMode("normal");
    await flush();
    expect(paintBlocks()).toEqual([true, false, true]);
  });

  it("slider changes while the eraser is active do not lift the block", async () => {
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(unsupportedPreset("smudge.kpp"));
    engine.setBlendMode("normal");
    engine.setBrushSize(12);
    await flush();
    expect(paintBlocks()).toEqual([true, true]);
  });
});

describe("Krita dynamics of a disk preset stay in the native engine", () => {
  /** A preset whose file has a size curve on pressure and a linear one on speed, as the Rust loader reports it. */
  function kppWithSizeCurves(): BrushPresetLoadResult {
    return loadResult({
      dynamicsCurves: [
        { param: "size", calculationMode: "add", sensor: "pressure", points: [{ inputValue: 0, outputValue: 0, isCorner: false }, { inputValue: 1, outputValue: 1, isCorner: false }] },
        { param: "size", calculationMode: "add", sensor: "velocity", points: [] },
      ],
    });
  }

  function mappingCalls(): Array<Record<string, unknown>> {
    return callsTo("rust_brush_set_dynamics_mapping");
  }

  it("the Studio shows every sensor the file holds, and parameters without curves are off", async () => {
    respondToLoad = async () => kppWithSizeCurves();
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();

    expect(engine.hasNativeLoadedPreset()).toBe(true);
    const multi = activeParams(engine).multiDynamics;
    expect(multi?.size?.isEnabled).toBe(true);
    expect(multi?.size?.calculationMode).toBe("add");
    expect(Object.keys(multi?.size?.sensors ?? {}).sort()).toEqual(["pressure", "velocity"]);
    expect(multi?.size?.sensors.pressure?.curvePoints).toEqual([{ inputValue: 0, outputValue: 0, isCorner: false }, { inputValue: 1, outputValue: 1, isCorner: false }]);
    expect(multi?.opacity?.isEnabled).toBe(false);
    expect(engine.getSizeDynamicsEnabled()).toBe(true);
  });

  it("an edit of size dynamics does not release the native brush or clear its dynamics", async () => {
    respondToLoad = async () => kppWithSizeCurves();
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    invokeMock.mockClear();

    const multi = activeParams(engine).multiDynamics ?? {};
    if (!multi.size) throw new Error("expected a size property");
    engine.updateActivePreset({ multiDynamics: { ...multi, size: { ...multi.size, calculationMode: "max" } } });
    await flush();

    expect(engine.hasNativeLoadedPreset()).toBe(true);
    expect(callsTo("rust_brush_clear_dynamics")).toEqual([]);
    expect(callsTo("rust_resource_set_active_tip")).toEqual([]);
    expect(lastConfigSent()).not.toHaveProperty("size_by_pressure");
  });

  it("turning size dynamics off writes only the size mappings, switched off, and keeps the native brush", async () => {
    respondToLoad = async () => kppWithSizeCurves();
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    invokeMock.mockClear();

    engine.setSizeDynamicsEnabled(false);
    await flush();

    expect(engine.hasNativeLoadedPreset()).toBe(true);
    expect(callsTo("rust_brush_clear_dynamics")).toEqual([]);
    expect(mappingCalls().length).toBeGreaterThan(0);
    for (const call of mappingCalls()) expect(call.param).toBe("size");
    const pressure = mappingCalls().find((call) => call.sensor === "pressure");
    expect(pressure).toMatchObject({ enabled: false, minOutput: 0, maxOutput: 1 });
    expect(callsTo("rust_brush_set_dynamics_calculation_mode")).toEqual([{ param: "size", mode: "add" }]);
    expect(engine.getSizeDynamicsEnabled()).toBe(false);
  });

  it("turning size dynamics back on re-enables the file's curve, with min 0", async () => {
    respondToLoad = async () => kppWithSizeCurves();
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    engine.setSizeDynamicsEnabled(false);
    await flush();
    invokeMock.mockClear();

    engine.setSizeDynamicsEnabled(true);
    await flush();

    const pressure = mappingCalls().find((call) => call.sensor === "pressure");
    expect(pressure).toMatchObject({ enabled: true, minOutput: 0, maxOutput: 1 });
    const lut = pressure?.lut as number[];
    expect(lut).toHaveLength(256);
    expect(lut[0]).toBeCloseTo(0, 5);
    expect(lut[255]).toBeCloseTo(1, 5);
    expect(callsTo("rust_brush_clear_dynamics")).toEqual([]);
  });

  it("a size edit sends the shown curve for each listed sensor and leaves unlisted sensors alone", async () => {
    respondToLoad = async () => kppWithSizeCurves();
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    invokeMock.mockClear();

    const flat = [{ inputValue: 0, outputValue: 0.5 }, { inputValue: 1, outputValue: 0.5 }];
    const multi = activeParams(engine).multiDynamics ?? {};
    engine.updateActivePreset({
      multiDynamics: { ...multi, size: { ...multi.size, sensors: { ...multi.size?.sensors, pressure: { isEnabled: true, minOutput: 0, maxOutput: 1, curvePoints: flat } } } },
    });
    // The Studio writes the edited property the same way the engine does on a switch.
    engine.setSizeDynamicsEnabled(true);
    await flush();

    const sensors = mappingCalls().map((call) => call.sensor);
    expect(sensors.sort()).toEqual(["pressure", "velocity"]);
    const pressure = mappingCalls().find((call) => call.sensor === "pressure");
    expect(pressure?.lut && (pressure.lut as number[])[128]).toBeCloseTo(0.5, 2);
  });

  it("switching to another brush and back keeps the edited size curve in the engine", async () => {
    respondToLoad = async () => kppWithSizeCurves();
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    const flat = [{ inputValue: 0, outputValue: 0.5 }, { inputValue: 1, outputValue: 0.5 }];
    const multi = activeParams(engine).multiDynamics ?? {};
    engine.updateActivePreset({
      multiDynamics: { ...multi, size: { ...multi.size, sensors: { pressure: { isEnabled: true, minOutput: 0, maxOutput: 1, curvePoints: flat } } } },
    });
    const edited = engine.getActiveBrush();
    if (!edited) throw new Error("no active brush");

    engine.setActiveBrush(diskPreset("other.kpp"));
    await flush();
    invokeMock.mockClear();
    engine.setActiveBrush(edited);
    await flush();

    expect(callsTo("rust_brush_load_preset")).toEqual([{ presetId: "ink.kpp" }]);
    const pressure = mappingCalls().find((call) => call.sensor === "pressure");
    expect(pressure).toMatchObject({ enabled: true, minOutput: 0 });
    expect((pressure?.lut as number[])[128]).toBeCloseTo(0.5, 2);
  });

  it("a brush with no edits reloads the file's curves on switch-back", async () => {
    respondToLoad = async () => kppWithSizeCurves();
    const engine = new DrawingAppEngine(16, 16);
    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();
    engine.setActiveBrush(diskPreset("other.kpp"));
    await flush();
    invokeMock.mockClear();

    engine.setActiveBrush(diskPreset("ink.kpp"));
    await flush();

    expect(callsTo("rust_brush_load_preset")).toEqual([{ presetId: "ink.kpp" }]);
    expect(activeParams(engine).multiDynamics?.size?.isEnabled).toBe(true);
    expect(engine.getSizeDynamicsEnabled()).toBe(true);
  });

  it("a tip edit still hands the brush back to the TS sync", async () => {
    respondToLoad = async () => kppWithSizeCurves();
    const engine = new DrawingAppEngine(16, 16);
    const preset = diskPreset("ink.kpp");
    engine.setActiveBrush(preset);
    await flush();
    expect(engine.hasNativeLoadedPreset()).toBe(true);

    const tip = pixelParams(preset).brushTip;
    if (tip.tipType !== "generated") throw new Error("expected a generated tip");
    engine.updateActivePreset({ brushTip: { ...tip, aspectRatio: 0.5 } });
    await flush();

    expect(engine.hasNativeLoadedPreset()).toBe(false);
  });
});
