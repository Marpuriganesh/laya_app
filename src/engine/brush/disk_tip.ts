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

/** Krita ranges the page's boxes clamp to. Rust clamps the same values again when they are set. */
export const TIP_RANGE = {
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
