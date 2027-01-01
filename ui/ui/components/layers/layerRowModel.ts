import type { LayerBlendMode, LayerItem } from "@/types/layer";

export interface BlendModeOption {
  readonly value: LayerBlendMode;
  readonly label: string;
  /** Short code shown on the layer row (Krita-style abbreviations). */
  readonly code: string;
}

export const BLEND_MODE_OPTIONS: readonly BlendModeOption[] = [
  { value: "normal", label: "Normal", code: "N" },
  { value: "multiply", label: "Multiply", code: "M" },
  { value: "parallel", label: "Krita Parallel", code: "Pa" },
  { value: "screen", label: "Screen", code: "Sc" },
  { value: "overlay", label: "Overlay", code: "O" },
  { value: "darken", label: "Darken", code: "Dk" },
  { value: "lighten", label: "Lighten", code: "Lt" },
  { value: "color-dodge", label: "Color Dodge", code: "CD" },
  { value: "color-burn", label: "Color Burn", code: "CB" },
  { value: "add", label: "Add", code: "Ad" },
  { value: "subtract", label: "Subtract", code: "Sb" },
  { value: "divide", label: "Divide", code: "Dv" },
  { value: "hard-light", label: "Hard Light", code: "HL" },
  { value: "soft-light", label: "Soft Light", code: "SL" },
  { value: "difference", label: "Difference", code: "Df" },
  { value: "exclusion", label: "Exclusion", code: "Ex" },
];

/** Looks up the row code for a blend mode; returns "?" only for a mode missing from the table. */
export function blendModeCode(mode: LayerBlendMode): string {
  return BLEND_MODE_OPTIONS.find((option) => option.value === mode)?.code ?? "?";
}

/** Label for a blend mode, falling back to the raw value if it is not in the table. */
export function blendModeLabel(mode: LayerBlendMode): string {
  return BLEND_MODE_OPTIONS.find((option) => option.value === mode)?.label ?? mode;
}

export function countNonBackgroundLayers(layers: readonly LayerItem[]): number {
  return layers.filter((layer) => !layer.isBackground).length;
}

/** Delete is allowed for a non-background layer only while another non-background layer remains. */
export function canDeleteLayer(layer: LayerItem, nonBackgroundCount: number): boolean {
  return !layer.isBackground && nonBackgroundCount > 1;
}
