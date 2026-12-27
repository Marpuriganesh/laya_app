// Read-only Brush Studio commands (src-tauri/src/studio_commands.rs). Rust maps the .kpp; the UI only shows it.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface StudioPointDto {
  input: number;
  output: number;
  isCorner: boolean;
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
  /** True when the engine applies this option to the dabs. Says what is painted, not what is stored. */
  painted: boolean;
}

/** Which auto-tip choices the engine paints. A choice outside these lists, or a `false` flag, is shown as not painted yet. */
export interface StudioAutoPaintedDto {
  /** Mask ids the engine draws (`default`, `gauss`). */
  masks: string[];
  /** Shape types the engine draws (`circle`). */
  shapes: string[];
  verticalFade: boolean;
  spikes: boolean;
  density: boolean;
  randomness: boolean;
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
      /** Krita `MaskGenerator type`: `circle`, or `rect` for a square. */
      shapeType: string;
      painted: StudioAutoPaintedDto;
    }
  | {
      kind: "predefined";
      brushType: string;
      fileName: string;
      scale: number;
      imageWidth: number | null;
      fileMissing: boolean;
      /** Krita `ColorAsMask`. The engine does not apply it yet. */
      colorAsMask: boolean;
      /** Krita `brushApplication`: 0 alpha mask, 1 image stamp. Not applied yet. */
      brushApplication: number;
      /** Krita `brightness`, -1 to 1. Not applied yet. */
      brightness: number;
      /** Krita `contrast`, 0 to 2. Not applied yet. */
      contrast: number;
      /** Krita `adjustmentMidpoint`, 0 to 255. Not applied yet. */
      adjustmentMidpoint: number;
    };

/** The tip's angle and size (`diameter`, or `scale * image width`; `null` when the image width is unknown) and shape. */
export type StudioTipDto = { angleRadians: number; size: number | null } & StudioTipShapeDto;

/** The file's `Texture/Pattern` values. The strength is the `Texture/Strength` option. */
export interface StudioTextureDto {
  enabled: boolean;
  /** Pattern file name. Shown as is; changing the file is not in the Studio yet. */
  patternFile: string;
  patternMissing: boolean;
  /** Raw Krita texturing mode number, 0 to 15. */
  mode: number;
  /** Modes the engine paints. Any other mode is not painted yet. */
  paintedModes: number[];
  scale: number;
  brightness: number;
  contrast: number;
  neutralPoint: number;
  invert: boolean;
  autoInvertOnErase: boolean;
  useSoftTexturing: boolean;
  cutoffLeft: number;
  cutoffRight: number;
  /** Krita cutoff policy: 0 disabled, 1 brush, 2 pattern. */
  cutoffPolicy: number;
  offsetX: number;
  offsetY: number;
  randomOffsetX: boolean;
  randomOffsetY: boolean;
}

/** One sensor of a curve option as `rust_studio_set` takes it. No points means linear. */
export interface StudioSensorEdit {
  id: string;
  points: { input: number; output: number; isCorner: boolean }[];
}

/** One quick-setting or dynamics edit, as `rust_studio_set` takes it. Rust clamps the value. */
export type StudioQuickChange =
  | { field: "size" | "opacity" | "flow"; value: number }
  | { field: "spacing"; value: number; auto: boolean }
  | { field: "scatterAxis"; axis: "x" | "y"; value: boolean }
  | { field: "optionEnabled"; kind: string; value: boolean }
  | { field: "optionStrength"; kind: string; value: number }
  | { field: "optionUseCurve"; kind: string; value: boolean }
  | { field: "optionCurveMode"; kind: string; value: number }
  | { field: "optionSensors"; kind: string; sensors: StudioSensorEdit[] }
  | { field: "textureEnabled" | "textureInvert" | "textureAutoInvertOnErase" | "textureSoftTexturing" | "textureRandomOffsetX" | "textureRandomOffsetY"; value: boolean }
  | { field: "textureMode" | "textureCutoffPolicy"; value: number }
  | { field: "textureScale" | "textureBrightness" | "textureContrast" | "textureNeutralPoint" | "textureCutoffLeft" | "textureCutoffRight"; value: number }
  | { field: "textureOffsetX" | "textureOffsetY"; value: number }
  | { field: "tipMaskId" | "tipShapeType"; value: string }
  | { field: "tipAntialias" | "tipColorAsMask" | "precisionAuto"; value: boolean }
  | { field: "tipBrushApplication" | "precisionLevel"; value: number }
  | { field: "tipBrightness" | "tipContrast" | "tipAdjustmentMidpoint"; value: number }
  | { field: "tipRatio" | "tipFadeHorizontal" | "tipFadeVertical" | "tipAngle" | "tipSpikes" | "tipDensity" | "tipRandomness"; value: number }
  /** Switches the tip to an auto (generated) tip. */
  | { field: "tipAuto" }
  /** Switches the tip to a predefined image: a plain file name in the brushes folder. */
  | { field: "tipFile"; fileName: string }
  /** Sets the texture pattern: a plain file name in the patterns folder. */
  | { field: "texturePattern"; fileName: string };

/** One file of a picker (tip images or patterns), with its thumbnail as PNG bytes. */
export interface StudioAsset {
  name: string;
  /** False when the engine does not paint the file (`.gih` tips). */
  painted: boolean;
  thumbnail: Uint8Array | null;
}

/** Wire form of `StudioAsset`: Tauri sends the thumbnail as a number array. */
interface StudioAssetWire {
  name: string;
  painted: boolean;
  thumbnail: number[] | null;
}

function toAssets(wire: StudioAssetWire[]): StudioAsset[] {
  return wire.map((asset) => ({ name: asset.name, painted: asset.painted, thumbnail: toImageBytes(asset.thumbnail) }));
}

/** Krita `KisPrecisionOption`. Each value is `null` when the preset does not store it. */
export interface StudioPrecisionDto {
  level: number | null;
  auto: boolean | null;
}

/** Unsaved values of one preset. `null` means the file's value is in use. */
export interface StudioQuickEdits {
  size: number | null;
  opacity: number | null;
  flow: number | null;
  spacing: { value: number; auto: boolean } | null;
}

export interface StudioSnapshot {
  revision: number;
  /** Unsaved quick settings of this preset, as Rust holds them. */
  unsaved: StudioQuickEdits;
  /** True when `unsaved` has any value. */
  dirty: boolean;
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
  precision: StudioPrecisionDto;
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

/** One stylus sample of a pad stroke, as `rust_studio_stroke_preview` takes it. `timeMs` counts from the stroke start. */
export interface StudioStrokePoint {
  x: number;
  y: number;
  pressure: number;
  tiltX: number;
  tiltY: number;
  timeMs: number;
}

/** RGBA8 pixels from a raw Tauri response. */
function toPixels(buffer: ArrayBuffer): Uint8ClampedArray<ArrayBuffer> {
  return new Uint8ClampedArray(buffer);
}

export const studioClient = {
  open: (presetId: string) => invoke<StudioSnapshot>("rust_studio_open", { presetId }),
  /** Sets one quick setting as unsaved. Resolves with the new revision. */
  setQuick: (presetId: string, change: StudioQuickChange) =>
    invoke<number>("rust_studio_set", { presetId, change }),
  /** Subscribes to `brush-changed`, the full snapshot Rust sends after every change, in every window. */
  onBrushChanged: (handler: (snapshot: StudioSnapshot) => void): Promise<UnlistenFn> =>
    listen<StudioSnapshot>("brush-changed", (event) => handler(event.payload)),
  /** PNG of the tip: the generated shape for an auto tip, the image for a predefined one. */
  tipImage: async (presetId: string) =>
    toImageBytes(await invoke<number[] | null>("rust_studio_tip_image", { presetId })),
  patternImage: async (presetId: string) =>
    toImageBytes(await invoke<number[] | null>("rust_studio_pattern_image", { presetId })),
  /** The tip images of the brushes folder, for the Brush Tip picker. */
  tipFiles: async () => toAssets(await invoke<StudioAssetWire[]>("rust_studio_tip_files")),
  /** The pattern files of the patterns folder, for the Texture picker. */
  patternFiles: async () => toAssets(await invoke<StudioAssetWire[]>("rust_studio_pattern_files")),
  /** RGBA8 of one stroke of the edited preset on a `width` x `height` pad. Does not touch the live engine. */
  strokePreview: async (presetId: string, width: number, height: number, points: StudioStrokePoint[], ink: [number, number, number]) =>
    toPixels((await invoke("rust_studio_stroke_preview", { presetId, width, height, points, ink })) as ArrayBuffer),
  /** RGBA8 of the standard S-curve preview of the edited preset. Does not touch the live engine. */
  stripPreview: async (presetId: string, width: number, height: number) =>
    toPixels((await invoke("rust_studio_strip_preview", { presetId, width, height })) as ArrayBuffer),
};
