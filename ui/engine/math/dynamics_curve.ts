/**
 * Dynamics Curve Math & Response Evaluation
 * Evaluates Krita, Procreate, and Photoshop-style dynamics response curves for brush sensors.
 * Implements Steffen Monotonic Cubic Spline Interpolation for smooth, non-oscillating curves.
 * 100% pure, side-effect free algorithmic module (1:1 translatable to Rust/C++).
 */

import type { DynamicsCurvePoint, DynamicsMapping } from "../../types/brush";

/**
 * Universal control point for a 2D response curve in normalized space [0.0 .. 1.0].
 */
export interface CurvePoint {
  readonly x: number; // Normalized input [0.0 .. 1.0] (e.g. raw pressure, speed)
  readonly y: number; // Normalized output [0.0 .. 1.0] (e.g. scaled size, opacity)
  /** Krita corner knot: second derivative 0 on each side, so the slope may break here. */
  readonly isCorner?: boolean;
}

/**
 * Clamps a number to the range [minimum, maximum].
 */
export function clampScalar(value: number, minimum: number, maximum: number): number {
  if (value < minimum) return minimum;
  if (value > maximum) return maximum;
  return value;
}

/**
 * Sorts, clamps and deduplicates curve points by x-coordinate. Adds no synthetic endpoints:
 * the stored points are the whole curve, and evaluators hold the first/last y flat outside them
 * (Krita KisCubicCurve). Empty input gives the linear default.
 */
export function sanitizeCurvePoints(points: readonly CurvePoint[]): CurvePoint[] {
  if (points.length === 0) {
    return [
      { x: 0.0, y: 0.0 },
      { x: 1.0, y: 1.0 },
    ];
  }

  // Clone and sort by x ascending
  const sorted = [...points].map((p) => ({
    x: clampScalar(p.x, 0.0, 1.0),
    y: clampScalar(p.y, 0.0, 1.0),
    isCorner: p.isCorner,
  })).sort((a, b) => a.x - b.x);

  // Remove duplicate x coordinates (keep later point)
  const deduped: CurvePoint[] = [];
  for (const pt of sorted) {
    if (deduped.length > 0 && Math.abs(deduped[deduped.length - 1].x - pt.x) < 1e-4) {
      deduped[deduped.length - 1] = pt;
    } else {
      deduped.push(pt);
    }
  }

  return deduped;
}

/**
 * Evaluates a smooth curve using Steffen's Monotonic Cubic Spline Interpolation.
 * Formula:
 *   Steffen M. (1990) "A Simple Method for Monotonic Interpolation in One Dimension",
 *   Astronomy and Astrophysics, 239, 443-450.
 *
 * Steffen's method guarantees that the interpolated curve is strictly monotonic in intervals
 * where the data is monotonic, preventing extraneous oscillations and overshoots above 1.0 or below 0.0.
 *
 * @param points Array of control points in [0, 1]
 * @param input Normalized input value in [0, 1]
 * @returns Smooth evaluated output in [0, 1]
 */
export function evaluateMonotonicCurve(points: readonly CurvePoint[], input: number): number {
  const sanitized = sanitizeCurvePoints(points);
  const clampedX = clampScalar(input, 0.0, 1.0);
  const n = sanitized.length;

  if (clampedX <= sanitized[0].x) return sanitized[0].y;
  if (clampedX >= sanitized[n - 1].x) return sanitized[n - 1].y;

  // 1. Calculate secant slopes (delta_i = (y_{i+1} - y_i) / h_i)
  const h: number[] = new Array(n - 1);
  const delta: number[] = new Array(n - 1);
  for (let i = 0; i < n - 1; i++) {
    h[i] = sanitized[i + 1].x - sanitized[i].x;
    delta[i] = h[i] > 1e-6 ? (sanitized[i + 1].y - sanitized[i].y) / h[i] : 0.0;
  }

  // 2. Calculate Steffen slopes (d_i) at each knot
  const d: number[] = new Array(n);
  // Endpoints
  d[0] = delta[0];
  d[n - 1] = delta[n - 2];

  // Interior knots
  for (let i = 1; i < n - 1; i++) {
    const p = (delta[i - 1] * h[i] + delta[i] * h[i - 1]) / (h[i - 1] + h[i]);
    if (delta[i - 1] * delta[i] <= 0.0) {
      d[i] = 0.0; // Local extremum: flatten slope to avoid overshoot
    } else {
      const signDelta = delta[i] >= 0.0 ? 1.0 : -1.0;
      d[i] =
        signDelta *
        Math.min(
          Math.abs(delta[i - 1]),
          Math.abs(delta[i]),
          0.5 * Math.abs(p)
        );
    }
  }

  // 3. Find the bounding interval [k, k+1]
  let k = 0;
  for (let i = 0; i < n - 1; i++) {
    if (clampedX >= sanitized[i].x && clampedX <= sanitized[i + 1].x) {
      k = i;
      break;
    }
  }

  const intervalH = h[k];
  if (intervalH < 1e-6) return sanitized[k].y;

  const dx = clampedX - sanitized[k].x;
  const c2 = (3.0 * delta[k] - 2.0 * d[k] - d[k + 1]) / intervalH;
  const c3 = (d[k] + d[k + 1] - 2.0 * delta[k]) / (intervalH * intervalH);

  const result = sanitized[k].y + d[k] * dx + c2 * dx * dx + c3 * dx * dx * dx;
  return clampScalar(result, 0.0, 1.0);
}

/**
 * Evaluates a smooth natural cubic spline through control points.
 * Natural boundary conditions: second derivative M[0] = 0 and M[n-1] = 0.
 * Guarantees C^2 continuity (continuous position, first derivative, and curvature)
 * giving Krita's signature fluid, responsive spline curve feel without stiff corners.
 */
export function evaluateNaturalSplineCurve(points: readonly CurvePoint[], input: number): number {
  const sanitized = sanitizeCurvePoints(points);
  const clampedX = clampScalar(input, 0.0, 1.0);
  const n = sanitized.length;

  // Flat hold outside the stored points (Krita KisCubicCurve).
  if (clampedX <= sanitized[0].x) return sanitized[0].y;
  if (clampedX >= sanitized[n - 1].x) return sanitized[n - 1].y;

  if (n === 2) {
    const h = sanitized[1].x - sanitized[0].x;
    if (h < 1e-6) return sanitized[0].y;
    const t = (clampedX - sanitized[0].x) / h;
    return clampScalar(sanitized[0].y + t * (sanitized[1].y - sanitized[0].y), 0.0, 1.0);
  }

  // Find second derivatives M_i via tridiagonal Thomas algorithm
  const cPrime = new Float32Array(n);
  const dPrime = new Float32Array(n);

  cPrime[0] = 0.0;
  dPrime[0] = 0.0;

  for (let i = 1; i < n - 1; i++) {
    // A corner knot keeps cPrime/dPrime at 0, so M[i] = 0 and the spline restarts on the far side.
    if (sanitized[i].isCorner) continue;
    const hPrev = sanitized[i].x - sanitized[i - 1].x;
    const hCurr = sanitized[i + 1].x - sanitized[i].x;
    if (hPrev < 1e-6 || hCurr < 1e-6) continue;

    const deltaPrev = (sanitized[i].y - sanitized[i - 1].y) / hPrev;
    const deltaCurr = (sanitized[i + 1].y - sanitized[i].y) / hCurr;

    const b = 2.0 * (hPrev + hCurr);
    const a = hPrev;
    const c = hCurr;
    const rhs = 6.0 * (deltaCurr - deltaPrev);

    const denom = b - a * cPrime[i - 1];
    if (Math.abs(denom) > 1e-6) {
      cPrime[i] = c / denom;
      dPrime[i] = (rhs - a * dPrime[i - 1]) / denom;
    }
  }

  const M = new Float32Array(n);
  M[n - 1] = 0.0;
  for (let i = n - 2; i >= 1; i--) {
    M[i] = dPrime[i] - cPrime[i] * M[i + 1];
  }

  // Locate the interval [k, k+1] for clampedX
  let k = 0;
  for (let i = 0; i < n - 1; i++) {
    if (clampedX >= sanitized[i].x && clampedX <= sanitized[i + 1].x) {
      k = i;
      break;
    }
  }

  const intervalH = sanitized[k + 1].x - sanitized[k].x;
  if (intervalH < 1e-6) return sanitized[k].y;

  const t = (clampedX - sanitized[k].x) / intervalH;
  const u = 1.0 - t;

  const splineY =
    u * sanitized[k].y +
    t * sanitized[k + 1].y +
    ((intervalH * intervalH) / 6.0) *
      ((u * u * u - u) * M[k] + (t * t * t - t) * M[k + 1]);

  return clampScalar(splineY, 0.0, 1.0);
}

/**
 * Precomputes an ultra-fast 256-sample lookup table (LUT) from curve points.
 * Hot rendering loops (Rust dab stamping, Wasm, shaders) query this in O(1) time:
 *   output = lut[(pressure * 255.0).round()]
 */
export function generateCurveLookupTable256(points: readonly CurvePoint[]): Float32Array {
  const lut = new Float32Array(256);
  for (let i = 0; i < 256; i++) {
    const inputRatio = i / 255.0;
    lut[i] = evaluateNaturalSplineCurve(points, inputRatio);
  }
  return lut;
}

/**
 * Generates an SVG path string ('M x y C ...') for smooth rendering in UI widgets.
 * Scales normalized [0..1] points to target pixel dimensions.
 */
export function generateSvgPathFromCurve(
  points: readonly CurvePoint[],
  pixelWidth: number,
  pixelHeight: number,
  samples: number = 64
): string {
  if (samples < 2) samples = 64;
  let path = "";

  for (let i = 0; i <= samples; i++) {
    const t = i / samples;
    const yVal = evaluateMonotonicCurve(points, t);
    // SVG y coordinates are inverted (0 at top, height at bottom)
    const px = t * pixelWidth;
    const py = (1.0 - yVal) * pixelHeight;

    if (i === 0) {
      path += `M ${px.toFixed(2)} ${py.toFixed(2)}`;
    } else {
      path += ` L ${px.toFixed(2)} ${py.toFixed(2)}`;
    }
  }

  return path;
}

// ============================================================================
// Standard Response Curve Presets (Krita & Procreate)
// ============================================================================

/**
 * 1:1 Linear Curve: default direct pressure response.
 */
export function createLinearCurve(): CurvePoint[] {
  return [
    { x: 0.0, y: 0.0 },
    { x: 1.0, y: 1.0 },
  ];
}

/**
 * Linear Down: inverted linear response.
 */
export function createLinearDownCurve(): CurvePoint[] {
  return [
    { x: 0.0, y: 1.0 },
    { x: 1.0, y: 0.0 },
  ];
}

/**
 * S-Curve: subtle low end with rapid high-contrast midtones (Procreate standard).
 */
export function createSCurve(): CurvePoint[] {
  return [
    { x: 0.0, y: 0.0 },
    { x: 0.35, y: 0.12 },
    { x: 0.65, y: 0.88 },
    { x: 1.0, y: 1.0 },
  ];
}

/**
 * Inverted S-Curve: inverted ease-in and ease-out.
 */
export function createInvertedSCurve(): CurvePoint[] {
  return [
    { x: 0.0, y: 1.0 },
    { x: 0.35, y: 0.88 },
    { x: 0.65, y: 0.12 },
    { x: 1.0, y: 0.0 },
  ];
}

/**
 * U-Cup: concave response dipping to minimum in the center.
 */
export function createCupCurve(): CurvePoint[] {
  return [
    { x: 0.0, y: 1.0 },
    { x: 0.5, y: 0.0 },
    { x: 1.0, y: 1.0 },
  ];
}

/**
 * Arch / Inverted U: convex response peaking to maximum in the center (bell-curve).
 */
export function createArchCurve(): CurvePoint[] {
  return [
    { x: 0.0, y: 0.0 },
    { x: 0.5, y: 1.0 },
    { x: 1.0, y: 0.0 },
  ];
}

/**
 * Exponential (J-Curve): slow initial response, accelerating sharply at high pressure.
 */
export function createExponentialCurve(): CurvePoint[] {
  return [
    { x: 0.0, y: 0.0 },
    { x: 0.70, y: 0.20 },
    { x: 1.0, y: 1.0 },
  ];
}

/**
 * Fast Rise (L-Curve / Logarithmic): rapid initial onset, flattening near the top.
 */
export function createLogarithmicCurve(): CurvePoint[] {
  return [
    { x: 0.0, y: 0.0 },
    { x: 0.30, y: 0.80 },
    { x: 1.0, y: 1.0 },
  ];
}

export interface CurvePresetDefinition {
  readonly id: string;
  readonly name: string;
  readonly symbol: string;
  readonly points: readonly CurvePoint[];
  readonly description: string;
}

export const KRITA_CURVE_PRESETS: readonly CurvePresetDefinition[] = [
  { id: "linear_up", name: "Linear Up", symbol: "/", points: createLinearCurve(), description: "Direct linear response" },
  { id: "linear_down", name: "Linear Down", symbol: "\\", points: createLinearDownCurve(), description: "Inverted linear response" },
  { id: "s_curve", name: "S-Curve", symbol: "S", points: createSCurve(), description: "Smooth ease in and out" },
  { id: "inverted_s", name: "Inverted S", symbol: "Z", points: createInvertedSCurve(), description: "Inverted ease in and out" },
  { id: "cup", name: "Cup", symbol: "U", points: createCupCurve(), description: "Concave response dipping in the middle" },
  { id: "arch", name: "Arch", symbol: "∩", points: createArchCurve(), description: "Convex dome peaking in the middle" },
  { id: "exponential", name: "Exponential", symbol: "J", points: createExponentialCurve(), description: "Slow start, rapid rise at end" },
  { id: "logarithmic", name: "Fast Rise", symbol: "L", points: createLogarithmicCurve(), description: "Fast initial rise, flattening at end" },
];

/**
 * Soft Response Curve: high initial sensitivity (gentle touch yields broad dabs).
 */
export function createSoftCurve(): CurvePoint[] {
  return [
    { x: 0.0, y: 0.0 },
    { x: 0.25, y: 0.55 },
    { x: 0.65, y: 0.88 },
    { x: 1.0, y: 1.0 },
  ];
}

/**
 * Firm Response Curve: requires firm stylus pressure before reaching max width.
 */
export function createFirmCurve(): CurvePoint[] {
  return [
    { x: 0.0, y: 0.0 },
    { x: 0.35, y: 0.12 },
    { x: 0.75, y: 0.50 },
    { x: 1.0, y: 1.0 },
  ];
}

/**
 * Deadzone Curve: ignores faint initial resting touches (<10% pressure).
 */
export function createDeadzoneCurve(): CurvePoint[] {
  return [
    { x: 0.0, y: 0.0 },
    { x: 0.10, y: 0.0 },
    { x: 0.60, y: 0.55 },
    { x: 1.0, y: 1.0 },
  ];
}

// ============================================================================
// Backward Compatibility with legacy DynamicsCurvePoint
// ============================================================================

export function evaluatePiecewiseLinearCurve(
  curvePoints: readonly DynamicsCurvePoint[],
  sensorInputValue: number
): number {
  if (curvePoints.length === 0) {
    return clampScalar(sensorInputValue, 0.0, 1.0);
  }
  const points = curvePoints.map(curvePointFromDynamics);
  return evaluateMonotonicCurve(points, sensorInputValue);
}

/**
 * Moves one knot to (x, y) and re-sorts by x, so the knot is found again at `index`.
 * Any knot may move in x, first and last included, as in Krita. x and y are clamped to [0, 1].
 * The knot keeps its corner flag.
 */
export function moveCurvePoint(
  points: readonly CurvePoint[],
  index: number,
  x: number,
  y: number
): { points: CurvePoint[]; index: number } {
  const moved: CurvePoint = { ...points[index], x: clampScalar(x, 0.0, 1.0), y: clampScalar(y, 0.0, 1.0) };
  const others = points.filter((_, i) => i !== index);
  const sorted = [...others, moved].sort((a, b) => a.x - b.x);
  return { points: sorted, index: sorted.indexOf(moved) };
}

/** Studio/Krita dynamics point to the curve point the evaluators use. The corner flag is kept. */
export function curvePointFromDynamics(point: DynamicsCurvePoint): CurvePoint {
  return { x: point.inputValue, y: point.outputValue, isCorner: point.isCorner === true };
}

/** Curve point back to a Studio/Krita dynamics point. Keeps the corner flag so an edit never drops it. */
export function dynamicsPointFromCurve(point: CurvePoint): DynamicsCurvePoint {
  return { inputValue: point.x, outputValue: point.y, isCorner: point.isCorner === true };
}

export function createLinearDynamicsCurve(): readonly DynamicsCurvePoint[] {
  return [
    { inputValue: 0.0, outputValue: 0.0 },
    { inputValue: 1.0, outputValue: 1.0 },
  ];
}

export function createEaseInDynamicsCurve(): readonly DynamicsCurvePoint[] {
  return [
    { inputValue: 0.0, outputValue: 0.0 },
    { inputValue: 0.5, outputValue: 0.25 },
    { inputValue: 1.0, outputValue: 1.0 },
  ];
}

export function createEaseOutDynamicsCurve(): readonly DynamicsCurvePoint[] {
  return [
    { inputValue: 0.0, outputValue: 0.0 },
    { inputValue: 0.5, outputValue: 0.75 },
    { inputValue: 1.0, outputValue: 1.0 },
  ];
}

export function evaluateDynamicsCurve(
  mappingOrPoints: DynamicsMapping | readonly DynamicsCurvePoint[] | null | undefined,
  sensorInputValue: number,
  fallbackValue: number = 1.0
): number {
  if (!mappingOrPoints) {
    return fallbackValue;
  }

  if ("isEnabled" in mappingOrPoints) {
    if (!mappingOrPoints.isEnabled) {
      return fallbackValue;
    }
    return evaluatePiecewiseLinearCurve(mappingOrPoints.curvePoints, sensorInputValue);
  }

  return evaluatePiecewiseLinearCurve(mappingOrPoints, sensorInputValue);
}
