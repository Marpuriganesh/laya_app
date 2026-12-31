import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";

const invokeMock = vi.hoisted(() => vi.fn());

/** The bridge checks availability with a dynamic Tauri import, which takes several macrotasks. */
async function flush(): Promise<void> {
  for (let tick = 0; tick < 10; tick++) {
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  }
}

function lutCalls(): Array<{ lut: number[] }> {
  return invokeMock.mock.calls
    .filter(([name]) => name === "rust_brush_set_pressure_lut")
    .map(([, args]) => args as { lut: number[] });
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
  invokeMock.mockImplementation(async () => undefined);
});

describe("Studio pressure curve reaches the native engine", () => {
  it("sends a 256-entry table for a curve with two or more points", async () => {
    globalDrawingEngine.setPressureCurve([
      { x: 0, y: 0 },
      { x: 1, y: 0.5 },
    ]);
    await flush();
    const [call] = lutCalls();
    expect(call.lut).toHaveLength(256);
    expect(call.lut[255]).toBeCloseTo(0.5, 5);
  });

  it("removing the curve sends an empty table, which clears the native LUT", async () => {
    globalDrawingEngine.setPressureCurve([
      { x: 0, y: 0 },
      { x: 1, y: 0.5 },
    ]);
    await flush();
    invokeMock.mockClear();
    globalDrawingEngine.setPressureCurve([]);
    await flush();
    expect(lutCalls()).toEqual([{ lut: [] }]);
    expect(globalDrawingEngine.getPressureLut()).toBeNull();
  });
});
