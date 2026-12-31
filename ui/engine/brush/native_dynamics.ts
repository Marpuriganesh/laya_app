/**
 * Krita dynamics for the Studio: maps a loaded preset's sensor curves onto the Studio's per-parameter state,
 * and writes one parameter's sensors to a bridge. The native engine stays the source of truth: these
 * functions only convert between its curves and the Studio's, and never draw.
 */

import type { DynamicsCalculationMode, DynamicsCurvePoint, MultiDynamicsConfig, SensorDynamicsConfig } from "@/types/brush";
import { curvePointFromDynamics, generateCurveLookupTable256 } from "@/engine/math/dynamics_curve";
import type { PresetCurveDto } from "@/engine/brush/rust_brush_bridge";

/** Every engine parameter the Studio stores dynamics for. A kpp brush gets an entry for each, even if empty. */
export const DYNAMICS_PARAM_IDS = ["size", "ratio", "spacing", "opacity", "flow", "softness", "angle", "jitter"] as const;

/** Krita curves are `(input, output)` on [0, 1]. A curve with no points is linear, as in Krita. */
const LINEAR_POINTS: readonly DynamicsCurvePoint[] = [
  { inputValue: 0, outputValue: 0 },
  { inputValue: 1, outputValue: 1 },
];

/** The part of a native bridge that receives dynamics. Both the Tauri and the wasm bridge fit. */
export interface DynamicsBridge {
  setDynamicsMapping(
    param: string,
    enabled: boolean,
    sensor: string,
    minOutput: number,
    maxOutput: number,
    lut: Float32Array
  ): void | Promise<void>;
  setDynamicsCalculationMode(param: string, mode: string): void | Promise<void>;
}

/** The file's `(input, output)` points as Studio curve points, or linear when the file has none. */
function curvePointsOf(points: PresetCurveDto["points"]): DynamicsCurvePoint[] {
  if (points.length < 2) return LINEAR_POINTS.map((point) => ({ ...point }));
  return points.map(({ inputValue, outputValue, isCorner }) => ({ inputValue, outputValue, isCorner }));
}

/**
 * The Studio's dynamics for a loaded preset: every sensor curve the engine holds, grouped by parameter.
 * Each sensor is on with min 0 and max 1, as Krita stores them. Parameters without a curve are off and empty.
 */
export function multiDynamicsFromPresetCurves(
  curves: readonly PresetCurveDto[]
): Record<string, MultiDynamicsConfig> {
  const result: Record<string, MultiDynamicsConfig> = {};
  for (const param of DYNAMICS_PARAM_IDS) {
    result[param] = { isEnabled: false, calculationMode: "multiply", sensors: {} };
  }
  for (const curve of curves) {
    const property = result[curve.param];
    if (!property) continue;
    const sensors: Record<string, SensorDynamicsConfig> = { ...property.sensors };
    sensors[curve.sensor] = {
      isEnabled: true,
      minOutput: 0,
      maxOutput: 1,
      curvePoints: curvePointsOf(curve.points),
    };
    result[curve.param] = {
      isEnabled: true,
      calculationMode: curve.calculationMode as DynamicsCalculationMode,
      sensors,
    };
  }
  return result;
}

/** True when a property modulates something: its switch is on (a missing switch is on) and one sensor is on. */
export function isPropertyActive(property: MultiDynamicsConfig | undefined): boolean {
  if (!property || property.isEnabled === false) return false;
  return Object.values(property.sensors).some((sensor) => sensor?.isEnabled === true);
}

/**
 * Writes one property's sensors to the bridge. Only the sensors listed are sent, so other sensors and other
 * parameters keep what the engine holds. A sensor is active when the property switch and its own switch are on.
 */
export function sendPropertyToBridge(bridge: DynamicsBridge, param: string, property: MultiDynamicsConfig): void {
  const switchOn = property.isEnabled !== false;
  for (const [sensor, config] of Object.entries(property.sensors)) {
    if (!config) continue;
    const points = config.curvePoints.length >= 2 ? config.curvePoints : LINEAR_POINTS;
    const lut = generateCurveLookupTable256(points.map(curvePointFromDynamics));
    void bridge.setDynamicsMapping(param, switchOn && config.isEnabled, sensor, 0, config.maxOutput ?? 1, lut);
  }
  void bridge.setDynamicsCalculationMode(param, property.calculationMode ?? "multiply");
}
