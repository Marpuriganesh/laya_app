// Read-only Brush Studio commands (src-tauri/src/studio_commands.rs). Rust maps the .kpp; the UI only shows it.
import { invoke } from "@tauri-apps/api/core";

export interface StudioPointDto {
  input: number;
  output: number;
}

export interface StudioSensorDto {
  /** File sensor id, e.g. `pressure`, `declination`. Shown with its Krita name by the UI. */
  id: string;
  /** Raw curve points. Empty means linear. */
  curve: StudioPointDto[];
}

export interface StudioOptionDto {
  /** Krita option name without the slash, e.g. `Size` or `Texture/Strength`. */
  kind: string;
  present: boolean;
  checkable: boolean;
  checked: boolean;
  useCurve: boolean;
  strength: number;
  /** Krita combine mode: 0 multiply, 1 add, 2 max, 3 min, 4 difference. */
  curveMode: number;
  sensors: StudioSensorDto[];
}

export type StudioTipShapeDto =
  | {
      kind: "auto";
      diameter: number;
      ratio: number;
      hfade: number;
      vfade: number;
      maskId: string;
      antialias: boolean;
      spikes: number;
      density: number;
      randomness: number;
    }
  | {
      kind: "predefined";
      brushType: string;
      fileName: string;
      scale: number;
      imageWidth: number | null;
      fileMissing: boolean;
    };

export type StudioTipDto = { angleRadians: number } & StudioTipShapeDto;

export interface StudioTextureDto {
  enabled: boolean;
  patternFile: string;
  scale: number;
  brightness: number;
  contrast: number;
  invert: boolean;
  /** Raw Krita texture mode number. */
  mode: number;
  patternMissing: boolean;
}

export interface StudioSnapshot {
  revision: number;
  presetId: string;
  name: string;
  paintopId: string;
  engineSupported: boolean;
  /** `erase` or `normal`. */
  blendMode: "erase" | "normal";
  erase: boolean;
  /** `buildup` or `wash`. */
  paintingMode: "buildup" | "wash";
  paintOpAction: number | null;
  airbrush: boolean;
  tags: string[];
  tip: StudioTipDto | null;
  spacing: { auto: boolean; fixed: number; autoCoeff: number };
  scatter: { axisX: boolean; axisY: boolean };
  options: StudioOptionDto[];
  texture: StudioTextureDto | null;
  /** Preset settings the engine does not apply, as the loader words them. */
  ignored: string[];
  warnings: string[];
}

/** Tauri returns image bytes as a plain number array; `null` means no image. */
function toImageBytes(bytes: number[] | null): Uint8Array | null {
  return bytes ? new Uint8Array(bytes) : null;
}

export const studioClient = {
  open: (presetId: string) => invoke<StudioSnapshot>("rust_studio_open", { presetId }),
  tipImage: async (presetId: string) =>
    toImageBytes(await invoke<number[] | null>("rust_studio_tip_image", { presetId })),
  patternImage: async (presetId: string) =>
    toImageBytes(await invoke<number[] | null>("rust_studio_pattern_image", { presetId })),
};
