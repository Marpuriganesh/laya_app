/**
 * Brush Preset & Dynamics Contracts
 * Defines the schema for brush presets, sensor dynamics mappings, and engine configurations.
 * Aligned with Krita's .kpp XML schema and Photoshop ABR brush definitions.
 */

import type { TextureBlendMode } from "./raster";
export type { TextureBlendMode };

/**
 * Configuration for paper texture / canvas grain modulation (Krita KisTextureOption).
 */
export interface BrushTextureConfig {
  readonly patternId: string;
  readonly name: string;
  readonly width: number;
  readonly height: number;
  /** 8-bit grayscale luminance bytes [0..255] */
  readonly bytes: Uint8Array | Uint8ClampedArray;
  /** Texture scale multiplier (default: 1.0) */
  readonly scale: number;
  /** Texture blend mode (Multiply, Subtract, Add, Screen, etc.) */
  readonly mode: TextureBlendMode;
  /** Modulation strength [0.0..1.0] (default: 1.0) */
  readonly strength: number;
  /** Whether texture strength scales with stylus pressure */
  readonly byPressure: boolean;
  /** Whether texture luminance is inverted */
  readonly invert?: boolean;
  /** Brightness adjustment [-1.0..1.0] */
  readonly brightness?: number;
  /** Contrast adjustment [0.0..2.0] */
  readonly contrast?: number;
}

/**
 * Sensor inputs that can drive brush dynamics parameters.
 * Directly mirrors Krita's <param name="..."> dynamics bindings.
 */
export type SensorInputName =
  | "pressure"
  | "tiltX"
  | "tiltY"
  | "tilt_elevation"
  | "tilt_azimuth"
  | "speed"
  | "velocity"
  | "rotation"
  | "random"
  | "distance"
  | "fade"
  | "stroke_direction"
  | "initial_stroke_direction";

/**
 * A single control point on a dynamics response curve.
 * Curves map normalized sensor input (0.0 to 1.0) to normalized parameter scaling (0.0 to 1.0).
 */
export interface DynamicsCurvePoint {
  readonly inputValue: number;   // 0.0 to 1.0 on sensor axis
  readonly outputValue: number;  // 0.0 to 1.0 on output axis
  readonly isCorner?: boolean;   // Krita corner knot (is_corner in the .kpp)
}

/**
 * A dynamics mapping linking a physical sensor to a brush parameter via a response curve.
 */
export interface DynamicsMapping {
  readonly sensorInput: SensorInputName;
  readonly curvePoints: readonly DynamicsCurvePoint[];
  readonly isEnabled: boolean;
}

/**
 * Tip shape type: generated algorithmic shape or predefined raster bitmap.
 */
export type BrushTipType = "generated" | "predefined" | "text";

/**
 * Procedurally generated brush tip (e.g., circular Gaussian, elliptical, or polygonal).
 */
export interface GeneratedBrushTip {
  readonly tipType: "generated";
  readonly diameter: number;          // Base tip diameter in pixels
  readonly hardness: number;          // 0.0 (fully soft/Gaussian) to 1.0 (hard edge)
  readonly aspectRatio: number;       // 1.0 = circular; < 1.0 = elliptical
  readonly angleRadians: number;      // Fixed tip rotation angle in radians
}

/**
 * Predefined raster tip mask (e.g. from Photoshop .abr or Krita .gbr).
 */
export interface PredefinedBrushTip {
  readonly tipType: "predefined";
  readonly imageData: Uint8ClampedArray;  // 8-bit grayscale alpha mask
  readonly width: number;
  readonly height: number;
}

export type BrushTip = GeneratedBrushTip | PredefinedBrushTip;

/**
 * Dynamic Pulled String (Leash / Lazy Mouse) configuration.
 */
export interface PullStringConfig {
  readonly enabled: boolean;
  readonly maxStringLength: number;        // Maximum leash length in pixels [10..480] (default: 60)
  readonly velocityMultiplier: number;     // Velocity scaling multiplier [0..40] (default: 3.0)
  readonly catchUpSpeed: number;           // Leash catch-up rate [0.05..1.0] (default: 0.20)
  readonly baseDeadzone: number;           // Base deadzone radius in pixels (default: 0)
  readonly connectToTipOnRelease: boolean; // Connect brush tip on release (default: false)
  readonly pressureSmoothing: number;      // Pressure response smoothing [0..1] (default: 0 = raw pressure)
  readonly weight?: number;                // Inertial weight factor [0..1] (default: 0.0)
}

export const DEFAULT_PULL_STRING_CONFIG: PullStringConfig = {
  enabled: false,
  maxStringLength: 36,
  velocityMultiplier: 1.5,
  catchUpSpeed: 0.35,
  baseDeadzone: 0.0,
  connectToTipOnRelease: false,
  pressureSmoothing: 0,
  weight: 0.0,
};

/**
 * Dynamic Moving Average stroke configuration for line art.
 */
export interface MovingAverageConfig {
  readonly enabled: boolean;
  readonly windowMs: number;             // Averaging window in milliseconds [0..2000] (default: 100)
  readonly velocityMultiplier: number;    // Velocity scaling multiplier [0..20.0] (default: 1.5)
  readonly weight?: number;               // Inertial weight factor [0..1] (default: 0.0)
}

export const DEFAULT_MOVING_AVERAGE_CONFIG: MovingAverageConfig = {
  enabled: false,
  windowMs: 100,
  velocityMultiplier: 1.5,
  weight: 0.0,
};

/**
 * Selectable stroke smoothing algorithm.
 */
export type SmoothingMode = "streamline" | "movingAverage" | "predictiveBezier" | "none";

/**
 * Configuration options for the stroke smoothing pipeline.
 */
export interface StrokeSmoothingConfig {
  readonly mode: SmoothingMode;
  /** Pulled String configuration */
  readonly pullString?: PullStringConfig;
  /** Dynamic Moving Average configuration */
  readonly movingAverage?: MovingAverageConfig;
  /** Streamline: catch-up pull string radius in pixels (1 to 150, default 20) */
  readonly streamlineStringRadiusPx: number;
  /** Streamline: base smoothing factor at zero velocity (0.0 to 1.0, default 0.1) */
  readonly streamlineBaseSmoothing: number;
  /** Streamline: max smoothing factor at high velocity (0.0 to 1.0, default 0.9) */
  readonly streamlineMaxSmoothing: number;
  /** Streamline: speed threshold where smoothing reaches maximum in px/sec (default 400) */
  readonly streamlineVelocityThresholdPxPerSec: number;
  /** Moving Average: sliding window point count (2 to 20, default 6) */
  readonly movingAverageWindowMs: number;
  /** Predictive Bézier: number of frames ahead to extrapolate (1 to 4, default 2) */
  readonly predictiveLookAheadFrames: number;
  /**
   * Set on every config written with independent switches: moving average and pull string each run when
   * their own `enabled` is true, so both can be on. Missing means legacy data (kpp, library, older saves):
   * `mode` alone picks the one stabilizer, and the `enabled` flags of the other are ignored.
   */
  readonly independentSwitches?: boolean;
}

export const DEFAULT_STROKE_SMOOTHING_CONFIG: StrokeSmoothingConfig = {
  mode: "movingAverage",
  movingAverage: DEFAULT_MOVING_AVERAGE_CONFIG,
  pullString: DEFAULT_PULL_STRING_CONFIG,
  streamlineStringRadiusPx: 4.0,
  streamlineBaseSmoothing: 0.15,
  streamlineMaxSmoothing: 0.5,
  streamlineVelocityThresholdPxPerSec: 600.0,
  movingAverageWindowMs: 50,
  predictiveLookAheadFrames: 2,
};

export type DynamicsCalculationMode = "multiply" | "add" | "max" | "min";

export interface SensorDynamicsConfig {
  readonly isEnabled: boolean;
  readonly curvePoints: readonly DynamicsCurvePoint[];
  readonly minOutput?: number;
  readonly maxOutput?: number;
}

export interface MultiDynamicsConfig {
  /** Switch for the whole parameter. Missing means on. */
  readonly isEnabled?: boolean;
  readonly calculationMode?: DynamicsCalculationMode;
  readonly sensors: Partial<Record<SensorInputName, SensorDynamicsConfig>>;
}

/**
 * Parameter block for Krita's Pixel Brush engine (paintopid="pixelbrush").
 */
export interface PixelBrushParameters {
  readonly engineId: "pixelbrush";
  readonly brushTip: BrushTip;
  readonly spacingFraction: number;       // Dab spacing as fraction of diameter (e.g. 0.1 = 10%). With autoSpacing: the coefficient
  /** Krita auto spacing (`useAutoSpacing`) of a .kpp tip: `spacingFraction` is then the auto coefficient. */
  readonly autoSpacing?: boolean;
  /** The fixed spacing and auto coefficient a .kpp stores. Only the one in use is `spacingFraction`. */
  readonly fixedSpacingFraction?: number;
  readonly autoSpacingCoeff?: number;
  readonly baseOpacity: number;           // 0.0 to 1.0
  readonly baseFlow: number;              // 0.0 to 1.0
  readonly baseSizePx: number;            // Nominal brush diameter in pixels
  readonly softness: number;              // Tip edge softness 0.0 to 1.0
  readonly scatterAmplitude: number;      // Random displacement amplitude (Krita Scatter strength)
  readonly scatterX: boolean;             // Krita Scatter axis X: offset along the stroke direction
  readonly scatterY: boolean;             // Krita Scatter axis Y: offset across the stroke direction
  readonly isAirbrushMode: boolean;       // Continuous spray while pointer stationary
  readonly sizeDynamics: DynamicsMapping | null;
  readonly opacityDynamics: DynamicsMapping | null;
  readonly flowDynamics: DynamicsMapping | null;
  readonly angleDynamics: DynamicsMapping | null;
  readonly scatterDynamics: DynamicsMapping | null;
  /** Multi-sensor dynamics configurations per parameter */
  readonly multiDynamics?: Partial<Record<string, MultiDynamicsConfig>>;
  /** Optional paper grain texture modulation (Krita KisTextureOption) */
  readonly grainTexture?: BrushTextureConfig | null;
}

/**
 * Parameter block for Krita's Color Smudge engine (paintopid="colorsmudge").
 */
export interface ColorSmudgeParameters {
  readonly engineId: "colorsmudge";
  readonly brushTip: BrushTip;
  readonly spacingFraction: number;
  readonly baseOpacity: number;
  readonly baseSizePx: number;
  readonly smudgeMode: "smearing" | "dulling";
  readonly colorRate: number;             // 0.0 to 1.0: foreground color injection rate
  readonly smudgeLength: number;          // 0.0 to 1.0: how far sampled color smears
  readonly smudgeRadius: number;          // In pixels
  readonly sampleAllLayers: boolean;
  readonly sizeDynamics: DynamicsMapping | null;
  readonly opacityDynamics: DynamicsMapping | null;
  readonly smudgeRateDynamics: DynamicsMapping | null;
}

/**
 * Parameter block for MyPaint natural media engine (paintopid="mypaint").
 */
export interface MyPaintParameters {
  readonly engineId: "mypaint";
  readonly mybJsonContent: string;        // Raw JSON string from .myb preset file
  readonly brushName: string;
}

export type BrushEngineParameters =
  | PixelBrushParameters
  | ColorSmudgeParameters
  | MyPaintParameters;

/**
 * Fully-resolved brush preset ready for consumption by DrawingAppEngine.
 */
export interface BrushPreset {
  readonly presetId: string;
  readonly displayName: string;
  readonly engineType: "pixelbrush" | "colorsmudge" | "mypaint";
  readonly thumbnailPngData: Uint8Array | null;
  readonly engineParameters: BrushEngineParameters;
  readonly smoothingConfig: StrokeSmoothingConfig;
  readonly tags: readonly string[];
  /** False when the brush's engine cannot be painted with yet ("Coming soon"). Missing means supported. */
  readonly engineSupported?: boolean;
}

/** Pressure smoothing values older builds defaulted to. They are not user choices, so they read as 0. */
const LEGACY_PRESSURE_SMOOTHING_DEFAULTS: readonly number[] = [0.35, 0.18];

/** Pressure smoothing is 0 unless the user set a value: missing or legacy default values become 0. */
export function effectivePressureSmoothing(value: number | undefined): number {
  if (value === undefined || LEGACY_PRESSURE_SMOOTHING_DEFAULTS.includes(value)) return 0;
  return value;
}

/**
 * The `mode` written next to the switches. Pull string wins when both are on, so `mode` only ever names a
 * stabilizer that is on. Nothing reads `mode` to decide what runs; it is kept for older builds and files.
 */
export function stabilizerModeFor(movingAverageOn: boolean, pullStringOn: boolean): SmoothingMode {
  if (pullStringOn) return "streamline";
  return movingAverageOn ? "movingAverage" : "none";
}

/** Which stabilizers run for a config. Legacy configs (no `independentSwitches`) run the one `mode` names. */
function stabilizerSwitches(config: StrokeSmoothingConfig): { movingAverage: boolean; pullString: boolean } {
  if (config.independentSwitches) {
    return { movingAverage: config.movingAverage?.enabled ?? false, pullString: config.pullString?.enabled ?? false };
  }
  return { movingAverage: config.mode === "movingAverage", pullString: config.mode === "streamline" };
}

/**
 * Resolves the stabilizer settings into a config whose `enabled` flags are the truth: legacy configs take
 * their flags from `mode`, the same as before the switches were independent. The result is marked
 * `independentSwitches`, so it is written as new data and reads back the same way.
 */
export function normalizeStabilizerConfig(config: StrokeSmoothingConfig): StrokeSmoothingConfig {
  const switches = stabilizerSwitches(config);
  return {
    ...config,
    mode: config.independentSwitches ? stabilizerModeFor(switches.movingAverage, switches.pullString) : config.mode,
    movingAverage: {
      ...DEFAULT_MOVING_AVERAGE_CONFIG,
      ...config.movingAverage,
      enabled: switches.movingAverage,
    },
    pullString: {
      ...DEFAULT_PULL_STRING_CONFIG,
      ...config.pullString,
      pressureSmoothing: effectivePressureSmoothing(config.pullString?.pressureSmoothing),
      enabled: switches.pullString,
    },
    independentSwitches: true,
  };
}
