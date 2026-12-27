// Pure helpers for the read-only Krita sections: names, matching of `ignored` lines, curve points.
import type { BrushStudioKritaCategoryId } from "./BrushStudioTypes";
import type { StudioPointDto } from "@/engine/brush/studio_client";

/** The snapshot option (`StudioOptionDto.kind`) each curve section shows. Sections not listed here are special. */
export const KRITA_OPTION_KIND: Partial<Record<BrushStudioKritaCategoryId, string>> = {
  krita_opacity: "Opacity",
  krita_flow: "Flow",
  krita_size: "Size",
  krita_softness: "Softness",
  krita_rotation: "Rotation",
  krita_ratio: "Ratio",
  krita_spacing: "Spacing",
  krita_scatter: "Scatter",
  krita_texture: "Texture/Strength",
};

/**
 * Lines of `ignored` that belong to each section. The loader words these lines (see preset_load.rs), so each
 * section claims the prefixes its settings start with. A line no section claims is listed separately.
 */
const IGNORED_MATCHERS: Record<BrushStudioKritaCategoryId, readonly RegExp[]> = {
  krita_tip: [/^(tip file|vertical fade|mask id)/i],
  krita_blending: [],
  krita_opacity: [/^opacity/i],
  krita_flow: [/^flow/i],
  krita_size: [/^size/i],
  krita_softness: [/^softness/i],
  krita_rotation: [/^rotation/i],
  krita_ratio: [/^ratio/i],
  krita_spacing: [/^spacing/i],
  krita_scatter: [/^scatter/i],
  krita_airbrush: [/^airbrush/i],
  krita_texture: [/^(texture|pattern file)/i],
};

/** Krita's sensor names for the ids a .kpp file uses. Unknown ids are shown as the file wrote them. */
const SENSOR_NAMES: Readonly<Record<string, string>> = {
  pressure: "Pressure",
  pressurein: "Pressure In",
  xtilt: "X Tilt",
  ytilt: "Y Tilt",
  declination: "Tilt Elevation",
  ascension: "Tilt Direction",
  speed: "Speed",
  drawingangle: "Drawing Angle",
  fuzzy: "Fuzzy per dab",
  fuzzystroke: "Fuzzy per stroke",
  distance: "Distance",
  time: "Time",
  rotation: "Rotation",
  random: "Random",
};

/** Krita combine mode names, indexed by the file's mode number. */
const CURVE_MODE_NAMES = ["Multiply", "Add", "Maximum", "Minimum", "Difference"] as const;

export function sensorLabel(sensorId: string): string {
  return SENSOR_NAMES[sensorId] ?? sensorId;
}

export function curveModeLabel(mode: number): string {
  return CURVE_MODE_NAMES[mode] ?? `Mode ${mode}`;
}

/** Splits `ignored` lines into those each section owns and those no section owns. */
export function ignoredForSection(ignored: readonly string[], category: BrushStudioKritaCategoryId): string[] {
  return ignored.filter((line) => IGNORED_MATCHERS[category].some((matcher) => matcher.test(line)));
}

export function unclaimedIgnored(ignored: readonly string[]): string[] {
  const allMatchers = Object.values(IGNORED_MATCHERS).flat();
  return ignored.filter((line) => !allMatchers.some((matcher) => matcher.test(line)));
}

/**
 * Points ready to draw: finite values only, clamped to 0..1 and sorted by input.
 * An empty result means a linear curve, as the file's empty sensor curve does.
 */
export function drawableCurvePoints(curve: readonly StudioPointDto[]): { x: number; y: number }[] {
  return curve
    .filter((point) => Number.isFinite(point.input) && Number.isFinite(point.output))
    .map((point) => ({ x: clamp01(point.input), y: clamp01(point.output) }))
    .sort((a, b) => a.x - b.x);
}

function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value));
}
