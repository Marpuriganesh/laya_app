// Brush Tip page of a disk (.kpp) preset. Rust owns the values (`StudioTipDto`, `StudioSnapshot.spacing`); this file
// names the Krita choices and ranges and turns a field edit into a `rust_studio_set` change. Nothing is kept in TS state.
import type { StudioQuickChange } from "@/engine/brush/studio_client";

/** Krita `MaskGenerator` ids with the names Krita's auto-brush page shows. */
export const TIP_MASK_OPTIONS: readonly { id: string; label: string }[] = [
  { id: "default", label: "Default" },
  { id: "soft", label: "Soft" },
  { id: "gauss", label: "Gaussian" },
];

/** Krita `MaskGenerator type` values with the names the auto-brush page shows. `rect` is Krita's square. */
export const TIP_SHAPE_OPTIONS: readonly { id: string; label: string }[] = [
  { id: "circle", label: "Circle" },
  { id: "rect", label: "Square" },
];

/** Krita `brushApplication` values with the names the page shows. */
export const TIP_APPLICATION_OPTIONS: readonly { id: string; label: string }[] = [
  { id: "0", label: "Alpha mask" },
  { id: "1", label: "Image stamp" },
];

/** Krita ranges the page's boxes clamp to. Rust clamps the same values again when they are set. */
export const TIP_RANGE = {
  /** Predefined tip brightness and contrast (`KisBrush`), and the adjustment midpoint (raw 0..255). */
  brightness: [-1, 1],
  contrast: [0, 2],
  midpoint: [0, 255],
  /** Krita `KisPrecisionOption` level. The app's assumed range, as in Rust. */
  precision: [1, 5],
  /** Size in pixels (`KisSizeOption`). */
  size: [0.01, 1000],
  ratio: [0.01, 1],
  /** Fades, density and randomness are fractions. */
  unit: [0, 1],
  angle: [0, 360],
  spikes: [2, 20],
  spacing: [0.01, 10],
} as const satisfies Record<string, readonly [number, number]>;

/** The suffix a choice or field carries when the engine does not paint it. */
export const NOT_PAINTED_YET = "not painted yet";

/** A label with "(not painted yet)" added when the engine does not paint the choice. */
export function paintedLabel(label: string, painted: boolean): string {
  return painted ? label : `${label} (${NOT_PAINTED_YET})`;
}

/** The field names of the tip edits Rust takes. Each is sent as its own `rust_studio_set` change. */
export type TipNumberField = "tipRatio" | "tipFadeHorizontal" | "tipFadeVertical" | "tipAngle" | "tipSpikes" | "tipDensity" | "tipRandomness";

/** A tip number edit as the `rust_studio_set` change for `field`. Rust clamps and validates the value. */
export function tipNumberChange(field: TipNumberField, value: number): StudioQuickChange {
  return { field, value };
}

/** Switches the tip to an auto tip. Rust keeps the size the tip had. */
export function tipAutoChange(): StudioQuickChange {
  return { field: "tipAuto" };
}

/** Switches the tip to the predefined image `fileName` (a plain name in the brushes folder). Rust checks the name. */
export function tipFileChange(fileName: string): StudioQuickChange {
  return { field: "tipFile", fileName };
}

/** A predefined tip's switch edit: `ColorAsMask`. */
export function tipFlagChange(field: "tipColorAsMask", value: boolean): StudioQuickChange {
  return { field, value };
}

/** A predefined tip's number edit: brightness, contrast, midpoint, or the brush application (0 or 1). */
export function tipImageNumberChange(field: "tipBrushApplication" | "tipBrightness" | "tipContrast" | "tipAdjustmentMidpoint", value: number): StudioQuickChange {
  return { field, value };
}

/** The precision level edit (`KisPrecisionOption/precisionLevel`). */
export function precisionLevelChange(value: number): StudioQuickChange {
  return { field: "precisionLevel", value };
}

/** The precision Auto edit (`KisPrecisionOption/AutoPrecisionEnabled`). */
export function precisionAutoChange(value: boolean): StudioQuickChange {
  return { field: "precisionAuto", value };
}

/** A tip choice edit: the mask id or the shape type. */
export function tipTextChange(field: "tipMaskId" | "tipShapeType", value: string): StudioQuickChange {
  return { field, value };
}

/** The size edit. It is the same `size` change the sidebar size uses, so both stay in step. */
export function sizeChange(value: number): StudioQuickChange {
  return { field: "size", value };
}

/** The spacing edit. `value` is the fixed spacing, or the auto coefficient when `auto` is on. */
export function spacingChange(value: number, auto: boolean): StudioQuickChange {
  return { field: "spacing", value, auto };
}

/** Radians (the file's unit) to the degrees Krita's angle box shows, in [0, 360). Rounded to two decimals. Rust takes degrees. */
export function degreesFromRadians(radians: number): number {
  const degrees = (((radians * 180) / Math.PI) % 360 + 360) % 360;
  return Math.round(degrees * 100) / 100;
}

/** Keeps `value` inside a Krita `[min, max]` range. */
export function clampToRange(value: number, [min, max]: readonly [number, number]): number {
  return Math.min(max, Math.max(min, value));
}
