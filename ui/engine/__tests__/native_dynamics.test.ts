import { describe, expect, it } from "vitest";
import type { MultiDynamicsConfig } from "@/types/brush";
import {
  DYNAMICS_PARAM_IDS,
  isPropertyActive,
  multiDynamicsFromPresetCurves,
  sendPropertyToBridge,
  type DynamicsBridge,
} from "@/engine/brush/native_dynamics";

interface MappingCall {
  param: string;
  enabled: boolean;
  sensor: string;
  minOutput: number;
  maxOutput: number;
  lut: Float32Array;
}

/** Records what a Studio write sends, as the scratchpad's wasm bridge and the Tauri bridge both receive it. */
function recordingBridge() {
  const mappings: MappingCall[] = [];
  const modes: Array<{ param: string; mode: string }> = [];
  const bridge: DynamicsBridge = {
    setDynamicsMapping: (param, enabled, sensor, minOutput, maxOutput, lut) => {
      mappings.push({ param, enabled, sensor, minOutput, maxOutput, lut });
    },
    setDynamicsCalculationMode: (param, mode) => {
      modes.push({ param, mode });
    },
  };
  return { bridge, mappings, modes };
}

const linearSizeCurve = { param: "size", calculationMode: "multiply", sensor: "pressure", points: [{ inputValue: 0, outputValue: 0, isCorner: false }, { inputValue: 1, outputValue: 1, isCorner: false }] };

describe("multiDynamicsFromPresetCurves", () => {
  it("groups every curve by parameter, with min 0 and max 1 as Krita stores them", () => {
    const multi = multiDynamicsFromPresetCurves([
      linearSizeCurve,
      { param: "size", calculationMode: "max", sensor: "velocity", points: [] },
    ]);
    expect(multi.size).toEqual({
      isEnabled: true,
      calculationMode: "max",
      sensors: {
        pressure: { isEnabled: true, minOutput: 0, maxOutput: 1, curvePoints: [{ inputValue: 0, outputValue: 0, isCorner: false }, { inputValue: 1, outputValue: 1, isCorner: false }] },
        velocity: { isEnabled: true, minOutput: 0, maxOutput: 1, curvePoints: [{ inputValue: 0, outputValue: 0 }, { inputValue: 1, outputValue: 1 }] },
      },
    });
  });

  it("gives every Studio parameter an entry, off and empty when the file has no curve", () => {
    const multi = multiDynamicsFromPresetCurves([]);
    expect(Object.keys(multi).sort()).toEqual([...DYNAMICS_PARAM_IDS].sort());
    for (const param of DYNAMICS_PARAM_IDS) expect(multi[param]).toEqual({ isEnabled: false, calculationMode: "multiply", sensors: {} });
  });

  it("ignores curves for a parameter the Studio does not know", () => {
    const multi = multiDynamicsFromPresetCurves([{ ...linearSizeCurve, param: "unknown" }]);
    expect(Object.values(multi).every((property) => property?.isEnabled === false)).toBe(true);
  });
});

describe("isPropertyActive", () => {
  const onSensor: MultiDynamicsConfig = {
    calculationMode: "multiply",
    sensors: { pressure: { isEnabled: true, curvePoints: [], minOutput: 0, maxOutput: 1 } },
  };

  it("is on when the switch is missing or on and a sensor is on", () => {
    expect(isPropertyActive(onSensor)).toBe(true);
    expect(isPropertyActive({ ...onSensor, isEnabled: true })).toBe(true);
  });

  it("is off with no property, a switched-off property, or no sensor on", () => {
    expect(isPropertyActive(undefined)).toBe(false);
    expect(isPropertyActive({ ...onSensor, isEnabled: false })).toBe(false);
    expect(isPropertyActive({ calculationMode: "multiply", sensors: {} })).toBe(false);
  });
});

describe("sendPropertyToBridge (Studio and scratchpad writes)", () => {
  it("sends each listed sensor with min 0 and the shown curve, and the calculation mode", () => {
    const { bridge, mappings, modes } = recordingBridge();
    sendPropertyToBridge(bridge, "size", multiDynamicsFromPresetCurves([linearSizeCurve]).size as MultiDynamicsConfig);
    expect(mappings).toHaveLength(1);
    expect(mappings[0]).toMatchObject({ param: "size", enabled: true, sensor: "pressure", minOutput: 0, maxOutput: 1 });
    expect(mappings[0].lut).toHaveLength(256);
    expect(mappings[0].lut[255]).toBeCloseTo(1, 5);
    expect(modes).toEqual([{ param: "size", mode: "multiply" }]);
  });

  it("switches every sensor off when the property switch is off, and keeps the sensor's own switch", () => {
    const { bridge, mappings } = recordingBridge();
    sendPropertyToBridge(bridge, "size", {
      isEnabled: false,
      calculationMode: "multiply",
      sensors: {
        pressure: { isEnabled: true, curvePoints: [{ inputValue: 0, outputValue: 0, isCorner: false }, { inputValue: 1, outputValue: 1, isCorner: false }], minOutput: 0, maxOutput: 1 },
        velocity: { isEnabled: false, curvePoints: [], minOutput: 0, maxOutput: 1 },
      },
    });
    expect(mappings.map((call) => [call.sensor, call.enabled])).toEqual([["pressure", false], ["velocity", false]]);
  });

  it("a curve with fewer than two points is sent as linear", () => {
    const { bridge, mappings } = recordingBridge();
    sendPropertyToBridge(bridge, "opacity", {
      calculationMode: "multiply",
      sensors: { pressure: { isEnabled: true, curvePoints: [], minOutput: 0, maxOutput: 1 } },
    });
    expect(mappings[0].lut[0]).toBeCloseTo(0, 5);
    expect(mappings[0].lut[255]).toBeCloseTo(1, 5);
  });
});
