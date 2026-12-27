// Texture page of a disk (.kpp) preset. Rust owns the values (`StudioTextureDto`); this file only names the Krita
// modes for the page and turns a field edit into a `rust_studio_set` change. Nothing is kept in TS state.
import type { StudioQuickChange, StudioTextureDto } from "@/engine/brush/studio_client";

/** Krita `KisTextureOptionData::TexturingMode`, indexed by the number Rust uses (`mode`). Names as Krita's chooser shows them. */
export const TEXTURE_MODE_NAMES: readonly string[] = [
  "Multiply",
  "Subtract",
  "Lightness Map",
  "Gradient Map",
  "Darken",
  "Overlay",
  "Color Dodge",
  "Color Burn",
  "Linear Dodge",
  "Linear Burn",
  "Hard Mix (Photoshop)",
  "Hard Mix Softer (Photoshop)",
  "Height",
  "Linear Height",
  "Height (Photoshop)",
  "Linear Height (Photoshop)",
];

/** Krita `CutoffPolicy`, indexed by the number Rust uses. */
export const CUTOFF_POLICY_NAMES: readonly string[] = ["Cut Off Disabled", "Cut Off Brush", "Cut Off Pattern"];

/** The label of a texturing mode, with "not painted yet" when the engine does not paint it. */
export function textureModeLabel(mode: number, paintedModes: readonly number[]): string {
  const name = TEXTURE_MODE_NAMES[mode] ?? `Mode ${mode}`;
  return paintedModes.includes(mode) ? name : `${name} (not painted yet)`;
}

/** The fields the page edits. Keys are the `StudioTextureDto` field names. */
export type TextureFieldKey = Exclude<keyof StudioTextureDto, "patternFile" | "patternMissing" | "paintedModes">;

/** The `rust_studio_set` field each texture field is sent as. `useSoftTexturing` is `textureSoftTexturing` on the wire. */
type TextureChangeField = Extract<StudioQuickChange["field"], `texture${string}`>;

const CHANGE_FIELD: Record<TextureFieldKey, TextureChangeField> = {
  enabled: "textureEnabled",
  mode: "textureMode",
  scale: "textureScale",
  brightness: "textureBrightness",
  contrast: "textureContrast",
  neutralPoint: "textureNeutralPoint",
  invert: "textureInvert",
  autoInvertOnErase: "textureAutoInvertOnErase",
  useSoftTexturing: "textureSoftTexturing",
  cutoffLeft: "textureCutoffLeft",
  cutoffRight: "textureCutoffRight",
  cutoffPolicy: "textureCutoffPolicy",
  offsetX: "textureOffsetX",
  offsetY: "textureOffsetY",
  randomOffsetX: "textureRandomOffsetX",
  randomOffsetY: "textureRandomOffsetY",
};

/** The `rust_studio_set` change for one texture field. Rust clamps and validates the value. */
export function textureFieldChange(key: TextureFieldKey, value: boolean | number): StudioQuickChange {
  return { field: CHANGE_FIELD[key], value } as StudioQuickChange;
}

/** Sets the texture pattern to `fileName`, a plain name in the patterns folder. Rust checks the name and the file. */
export function texturePatternChange(fileName: string): StudioQuickChange {
  return { field: "texturePattern", fileName };
}

/** Numbers a text box can give: a blank or non-finite entry is not an edit. */
export function parseTextureNumber(raw: string): number | null {
  if (raw.trim() === "") return null;
  const parsed = Number(raw);
  return Number.isFinite(parsed) ? parsed : null;
}
