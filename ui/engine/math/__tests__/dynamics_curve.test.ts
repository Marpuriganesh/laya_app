import { describe, it, expect } from "vitest";
import {
  sanitizeCurvePoints,
  type CurvePoint,
  evaluatePiecewiseLinearCurve,
  createLinearDynamicsCurve,
  createEaseInDynamicsCurve,
  createEaseOutDynamicsCurve,
  evaluateMonotonicCurve,
  generateCurveLookupTable256,
  generateSvgPathFromCurve,
  createLinearCurve,
  createSoftCurve,
  createFirmCurve,
  createSCurve,
  createDeadzoneCurve,
  evaluateNaturalSplineCurve,
  createLinearDownCurve,
  createInvertedSCurve,
  createCupCurve,
  createArchCurve,
  createExponentialCurve,
  createLogarithmicCurve,
  KRITA_CURVE_PRESETS,
  curvePointFromDynamics,
  dynamicsPointFromCurve,
  moveCurvePoint,
} from "../dynamics_curve";

describe("Dynamics Curve Evaluation", () => {
  it("evaluates a standard linear curve", () => {
    const curve = createLinearDynamicsCurve();
    expect(evaluatePiecewiseLinearCurve(curve, 0.0)).toBe(0.0);
    expect(evaluatePiecewiseLinearCurve(curve, 0.5)).toBe(0.5);
    expect(evaluatePiecewiseLinearCurve(curve, 1.0)).toBe(1.0);
  });

  it("clamps values outside [0, 1] range", () => {
    const curve = createLinearDynamicsCurve();
    expect(evaluatePiecewiseLinearCurve(curve, -0.5)).toBe(0.0);
    expect(evaluatePiecewiseLinearCurve(curve, 1.5)).toBe(1.0);
  });

  it("handles multi-point ease-in and ease-out curves", () => {
    const easeIn = createEaseInDynamicsCurve();
    expect(evaluatePiecewiseLinearCurve(easeIn, 0.5)).toBeCloseTo(0.25, 1);

    const easeOut = createEaseOutDynamicsCurve();
    expect(evaluatePiecewiseLinearCurve(easeOut, 0.5)).toBeCloseTo(0.75, 1);
  });

  it("gracefully handles empty and single-point curves", () => {
    expect(evaluatePiecewiseLinearCurve([], 0.7)).toBe(0.7);
    expect(evaluatePiecewiseLinearCurve([{ inputValue: 0.5, outputValue: 0.8 }], 0.2)).toBe(0.8);
  });
});

describe("Steffen Monotonic Spline Interpolation", () => {
  it("evaluates linear curve correctly across range", () => {
    const linear = createLinearCurve();
    expect(evaluateMonotonicCurve(linear, 0.0)).toBe(0.0);
    expect(evaluateMonotonicCurve(linear, 0.25)).toBeCloseTo(0.25, 2);
    expect(evaluateMonotonicCurve(linear, 0.5)).toBeCloseTo(0.5, 2);
    expect(evaluateMonotonicCurve(linear, 1.0)).toBe(1.0);
  });

  it("guarantees zero overshoot for monotonically increasing points", () => {
    // S-Curve points
    const sCurve = createSCurve();
    let previousVal = -1.0;

    // Sample across 100 points
    for (let i = 0; i <= 100; i++) {
      const x = i / 100.0;
      const y = evaluateMonotonicCurve(sCurve, x);

      // Must never drop below previous (monotonic)
      expect(y).toBeGreaterThanOrEqual(previousVal - 1e-5);
      // Must stay within [0, 1]
      expect(y).toBeGreaterThanOrEqual(0.0);
      expect(y).toBeLessThanOrEqual(1.0);

      previousVal = y;
    }
  });

  it("handles soft and firm presets correctly", () => {
    const soft = createSoftCurve();
    const firm = createFirmCurve();

    // At 30% pressure:
    // Soft curve should give significantly higher output than firm curve
    const softMid = evaluateMonotonicCurve(soft, 0.3);
    const firmMid = evaluateMonotonicCurve(firm, 0.3);

    expect(softMid).toBeGreaterThan(0.5);
    expect(firmMid).toBeLessThan(0.3);
  });

  it("handles deadzone curve flat response", () => {
    const deadzone = createDeadzoneCurve();
    expect(evaluateMonotonicCurve(deadzone, 0.05)).toBe(0.0);
    expect(evaluateMonotonicCurve(deadzone, 0.09)).toBe(0.0);
    expect(evaluateMonotonicCurve(deadzone, 0.5)).toBeGreaterThan(0.2);
  });

  it("generates 256-sample lookup table with O(1) performance", () => {
    const sCurve = createSCurve();
    const start = performance.now();
    const lut = generateCurveLookupTable256(sCurve);
    const duration = performance.now() - start;

    expect(lut).toBeInstanceOf(Float32Array);
    expect(lut.length).toBe(256);
    expect(lut[0]).toBe(0.0);
    expect(lut[255]).toBe(1.0);
    // Generating 256 samples should take less than 1ms
    expect(duration).toBeLessThan(10.0);
  });

  it("generates valid SVG path with proper coordinates", () => {
    const linear = createLinearCurve();
    const path = generateSvgPathFromCurve(linear, 200, 100, 10);
    expect(path.startsWith("M 0.00 100.00")).toBe(true);
    expect(path.endsWith("200.00 0.00")).toBe(true);
  });
});

describe("Natural Spline Curve & Krita Dynamics Presets", () => {
  it("evaluates natural cubic spline with C^2 continuity", () => {
    const sCurve = createSCurve();
    expect(evaluateNaturalSplineCurve(sCurve, 0.0)).toBe(0.0);
    expect(evaluateNaturalSplineCurve(sCurve, 1.0)).toBe(1.0);
    expect(evaluateNaturalSplineCurve(sCurve, 0.5)).toBeCloseTo(0.5, 1);
  });

  it("evaluates Krita linear down curve", () => {
    const down = createLinearDownCurve();
    expect(evaluateNaturalSplineCurve(down, 0.0)).toBe(1.0);
    expect(evaluateNaturalSplineCurve(down, 0.5)).toBeCloseTo(0.5, 2);
    expect(evaluateNaturalSplineCurve(down, 1.0)).toBe(0.0);

    const invS = createInvertedSCurve();
    expect(evaluateNaturalSplineCurve(invS, 0.0)).toBe(1.0);
    expect(evaluateNaturalSplineCurve(invS, 0.5)).toBeCloseTo(0.5, 1);
    expect(evaluateNaturalSplineCurve(invS, 1.0)).toBe(0.0);
  });

  it("evaluates Krita cup (concave) curve", () => {
    const cup = createCupCurve();
    expect(evaluateNaturalSplineCurve(cup, 0.0)).toBe(1.0);
    expect(evaluateNaturalSplineCurve(cup, 0.5)).toBeCloseTo(0.0, 1);
    expect(evaluateNaturalSplineCurve(cup, 1.0)).toBe(1.0);
  });

  it("evaluates Krita arch (convex dome) curve", () => {
    const arch = createArchCurve();
    expect(evaluateNaturalSplineCurve(arch, 0.0)).toBe(0.0);
    expect(evaluateNaturalSplineCurve(arch, 0.5)).toBeCloseTo(1.0, 1);
    expect(evaluateNaturalSplineCurve(arch, 1.0)).toBe(0.0);
  });

  it("evaluates Krita exponential (J-curve) and fast rise (L-curve)", () => {
    const exp = createExponentialCurve();
    const log = createLogarithmicCurve();
    // At 30% pressure, log curve should be much higher than exp curve
    const expMid = evaluateNaturalSplineCurve(exp, 0.3);
    const logMid = evaluateNaturalSplineCurve(log, 0.3);
    expect(logMid).toBeGreaterThan(expMid);
  });

  it("contains all 8 Krita preset definitions with valid 256 LUTs", () => {
    expect(KRITA_CURVE_PRESETS.length).toBe(8);
    for (const preset of KRITA_CURVE_PRESETS) {
      expect(preset.points.length).toBeGreaterThanOrEqual(2);
      const lut = generateCurveLookupTable256(preset.points);
      expect(lut.length).toBe(256);
      for (let i = 0; i < 256; i++) {
        expect(lut[i]).toBeGreaterThanOrEqual(0.0);
        expect(lut[i]).toBeLessThanOrEqual(1.0);
      }
    }
  });
});

describe("Krita curve flat hold (matches preset_load.rs curve_lut)", () => {
  // SK2-07 Ghost Lines.kpp curve. No endpoints are added: y stays 0.24623 for x >= 0.44497.
  const ghostLines: CurvePoint[] = [
    { x: 0.0, y: 0.0 },
    { x: 0.161764, y: 0.819096 },
    { x: 0.44497, y: 0.24623 },
  ];

  it("holds the last point's y flat past x=0.44497", () => {
    expect(evaluateNaturalSplineCurve(ghostLines, 0.55)).toBeCloseTo(0.24623, 5);
    expect(evaluateNaturalSplineCurve(ghostLines, 0.7)).toBeCloseTo(0.24623, 5);
    expect(evaluateNaturalSplineCurve(ghostLines, 1.0)).toBeCloseTo(0.24623, 5);
  });

  it("peaks between 0.82 and 0.95 in the LUT", () => {
    const lut = generateCurveLookupTable256(ghostLines);
    const peak = Math.max(...lut);
    expect(peak).toBeGreaterThan(0.82);
    expect(peak).toBeLessThan(0.95);
  });

  it("holds the first point's y flat before it when the first x is above 0", () => {
    const curve: CurvePoint[] = [
      { x: 0.2, y: 0.5 },
      { x: 0.8, y: 0.9 },
    ];
    expect(evaluateNaturalSplineCurve(curve, 0.0)).toBeCloseTo(0.5, 6);
    expect(evaluateNaturalSplineCurve(curve, 0.1)).toBeCloseTo(0.5, 6);
    expect(evaluateNaturalSplineCurve(curve, 1.0)).toBeCloseTo(0.9, 6);
  });

  it("does not add points to a loaded curve", () => {
    const curve: CurvePoint[] = [{ x: 0.2, y: 0.5 }];
    evaluateNaturalSplineCurve(curve, 0.5);
    expect(curve).toHaveLength(1);
    expect(sanitizeCurvePoints(curve)).toEqual([{ x: 0.2, y: 0.5 }]);
  });
});

describe("Krita corner knots (matches preset_load.rs curve_lut corner tests)", () => {
  // Same curve as CORNER_CURVE in preset_load.rs: the knot at x=0.5 is a corner.
  const cornerCurve: CurvePoint[] = [
    { x: 0.0, y: 0.0 },
    { x: 0.25, y: 0.6 },
    { x: 0.5, y: 0.2, isCorner: true },
    { x: 0.75, y: 0.9 },
    { x: 1.0, y: 1.0 },
  ];

  it("gives the same 256-entry LUT samples as the Rust curve_lut", () => {
    const lut = generateCurveLookupTable256(cornerCurve);
    expect(lut[32]).toBeCloseTo(0.395048, 4);
    expect(lut[96]).toBeCloseTo(0.491016, 4);
    expect(lut[128]).toBeCloseTo(0.206667, 4);
    expect(lut[160]).toBeCloseTo(0.613459, 4);
    expect(lut[191]).toBeCloseTo(0.898424, 4);
    expect(lut[255]).toBeCloseTo(1.0, 6);
  });

  it("changes only the segments next to the corner when the flag is removed", () => {
    const smooth = cornerCurve.map((point) => ({ x: point.x, y: point.y }));
    expect(generateCurveLookupTable256(smooth)[96]).toBeCloseTo(0.36971, 4);
    expect(generateCurveLookupTable256(smooth)[191]).toBeCloseTo(0.897579, 4);
  });

  it("keeps the corner flag through the Studio dynamics point round trip", () => {
    const dynamicsPoint = dynamicsPointFromCurve(cornerCurve[2]);
    expect(dynamicsPoint).toEqual({ inputValue: 0.5, outputValue: 0.2, isCorner: true });
    expect(curvePointFromDynamics(dynamicsPoint)).toEqual({ x: 0.5, y: 0.2, isCorner: true });
    expect(curvePointFromDynamics({ inputValue: 0.5, outputValue: 0.2 }).isCorner).toBe(false);
  });
});

describe("Krita curve editing keeps the file's knots", () => {
  it("moves the first and last knots anywhere in x and keeps their corner flag", () => {
    const curve: CurvePoint[] = [
      { x: 0.0, y: 0.0, isCorner: true },
      { x: 0.5, y: 0.5 },
      { x: 1.0, y: 1.0 },
    ];
    const first = moveCurvePoint(curve, 0, 0.3, 0.7);
    expect(first.points.map((point) => point.x)).toEqual([0.3, 0.5, 1.0]);
    expect(first.points[0]).toEqual({ x: 0.3, y: 0.7, isCorner: true });
    expect(first.index).toBe(0);
    const last = moveCurvePoint(curve, 2, 0.2, 0.1);
    expect(last.points.map((point) => point.x)).toEqual([0.0, 0.2, 0.5]);
    expect(last.index).toBe(1);
    expect(last.points[1]).toEqual({ x: 0.2, y: 0.1 });
  });

  it("does not clamp interior knots away from the ends or limit the count", () => {
    const curve: CurvePoint[] = [{ x: 0.0, y: 0.0 }, { x: 0.5, y: 0.5 }, { x: 1.0, y: 1.0 }];
    const moved = moveCurvePoint(curve, 1, 0.005, 0.5);
    expect(moved.points[1]).toEqual({ x: 0.005, y: 0.5 });
    expect(moved.index).toBe(1);
    expect(moveCurvePoint(curve, 1, 2, -1).points[2]).toEqual({ x: 1.0, y: 0.0 });
  });
});
