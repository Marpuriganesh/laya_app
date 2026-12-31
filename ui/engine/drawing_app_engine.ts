/**
 * Drawing App Engine Facade
 * Clean, lightweight orchestrator connecting the UI presentation layer
 * with the drawing canvas.
 */

import type { BrushPreset, MultiDynamicsConfig, PixelBrushParameters, StrokeSmoothingConfig, PullStringConfig, MovingAverageConfig } from "@/types/brush";
import { DEFAULT_STROKE_SMOOTHING_CONFIG, DEFAULT_PULL_STRING_CONFIG, DEFAULT_MOVING_AVERAGE_CONFIG, normalizeStabilizerConfig, stabilizerModeFor } from "@/types/brush";
import type { IDrawingEngine } from "@/types/engine";
import { DEFAULT_ARTWORK_HEIGHT, DEFAULT_ARTWORK_WIDTH } from "@/types/document";
import type { BlendMode, IRasterTarget } from "@/types/raster";
import type { StrokePoint } from "@/types/stroke";
import { Canvas2dRasterTarget } from "./raster/canvas2d_raster_target";
import { MemoryRasterBuffer } from "./raster/memory_raster_buffer";
import { globalRustBrushBridge, type BrushPresetLoadResult, type PresetCurveDto } from "./brush/rust_brush_bridge";
import { globalWasmBrushBridge } from "./wasm/wasm_brush_bridge";
import { generateCurveLookupTable256, type CurvePoint } from "./math/dynamics_curve";
import { deepEqual } from "./brush/preset_repository";
import { diskQuickSettings, type QuickValues } from "./brush/disk_quick_settings";
import type { StudioQuickChange } from "./brush/studio_client";
import { isPropertyActive, multiDynamicsFromPresetCurves, sendPropertyToBridge } from "./brush/native_dynamics";

/** The four quick settings of the engine at one moment, for finding what a call changed. */
interface NativeQuickState {
  size: number;
  opacity: number;
  flow: number;
  spacing: number;
  auto: boolean;
}

/** The engine parameters a Rust quick-value update sets. Spacing follows the Studio: coefficient in auto mode. */
function quickValuesAsParams(values: QuickValues): Partial<PixelBrushParameters> {
  const spacing = values.spacing;
  return {
    ...(values.size !== undefined ? { baseSizePx: values.size } : {}),
    ...(values.opacity !== undefined ? { baseOpacity: values.opacity } : {}),
    ...(values.flow !== undefined ? { baseFlow: values.flow } : {}),
    ...(spacing
      ? {
          spacingFraction: spacing.value,
          autoSpacing: spacing.auto,
          ...(spacing.auto ? { autoSpacingCoeff: spacing.value } : { fixedSpacingFraction: spacing.value }),
        }
      : {}),
  };
}

/**
 * A disk preset is a `.kpp` file in the presets folder. Its id is the file name.
 * Built-ins (`default-*`), session copies and imports are not disk presets.
 */
export function isDiskPresetId(presetId: string): boolean {
  return presetId.endsWith(".kpp");
}

/**
 * Parameters whose edit hands a `.kpp` brush back to the TS sync: the tip and texture, and airbrush mode,
 * which has no native edit path yet. Dynamics are not here: the engine keeps them and an edit only changes
 * the property it touches (see `pushNativeProperty`).
 */
const NATIVE_RELEASING_FIELDS = ["brushTip", "grainTexture", "isAirbrushMode"] as const satisfies readonly (keyof PixelBrushParameters)[];

/** Compares two parameter values. Binary data is compared by length, so a large texture is not serialized. */
function sameParameterValue(left: unknown, right: unknown): boolean {
  const summarizeBinary = (_key: string, value: unknown) =>
    ArrayBuffer.isView(value) ? { byteLength: value.byteLength } : value;
  return JSON.stringify(left, summarizeBinary) === JSON.stringify(right, summarizeBinary);
}

/**
 * True when `updates` changes a field the native loader sets. An unchanged value keeps the native brush.
 * A missing optional field and `null` are the same "no value": a deep clone writes `null` where the
 * original has no key, and that must not look like an edit.
 */
function changesNativeReleasingField(current: PixelBrushParameters, updates: Partial<PixelBrushParameters>): boolean {
  return NATIVE_RELEASING_FIELDS.some(
    (field) => field in updates && !sameParameterValue(current[field] ?? null, updates[field] ?? null)
  );
}

/**
 * True when a brush carries stabilizer settings different from the app default. A default value means
 * "nothing saved": Krita imports and presets without saved smoothing both come back as the default.
 */
function hasUserSavedSmoothing(config: StrokeSmoothingConfig | null | undefined): config is StrokeSmoothingConfig {
  return config !== null && config !== undefined && !deepEqual(config, DEFAULT_STROKE_SMOOTHING_CONFIG);
}

/**
 * Creates default brush preset configuration.
 */
export function createDefaultStudioPenPreset(): BrushPreset {
  const defaultParams: PixelBrushParameters = {
    engineId: "pixelbrush",
    brushTip: {
      tipType: "generated",
      diameter: 24,
      hardness: 0.85,
      aspectRatio: 1.0,
      angleRadians: 0.0,
    },
    spacingFraction: 0.12,
    baseOpacity: 1.0,
    baseFlow: 1.0,
    baseSizePx: 24,
    softness: 0.15,
    scatterAmplitude: 0.0,
    scatterX: true,
    scatterY: true,
    isAirbrushMode: false,
    sizeDynamics: {
      sensorInput: "pressure",
      curvePoints: [
        { inputValue: 0.0, outputValue: 0.15 },
        { inputValue: 1.0, outputValue: 1.0 },
      ],
      isEnabled: true,
    },
    opacityDynamics: null,
    flowDynamics: null,
    angleDynamics: null,
    scatterDynamics: null,
  };

  return {
    presetId: "default-studio-pen",
    displayName: "Studio Pen",
    engineType: "pixelbrush",
    thumbnailPngData: null,
    engineParameters: defaultParams,
    smoothingConfig: {
      ...DEFAULT_STROKE_SMOOTHING_CONFIG,
      mode: "movingAverage",
      movingAverage: {
        enabled: true,
        windowMs: 100,
        velocityMultiplier: 1.5,
        weight: 0.8,
      },
      pullString: {
        ...DEFAULT_PULL_STRING_CONFIG,
        enabled: false,
      },
    },
    tags: ["Inking", "Default"],
  };
}

export function createDefaultTechnicalPencilPreset(): BrushPreset {
  return {
    presetId: "default-technical-pencil",
    displayName: "Technical Pencil",
    engineType: "pixelbrush",
    thumbnailPngData: null,
    engineParameters: {
      engineId: "pixelbrush",
      brushTip: {
        tipType: "generated",
        diameter: 8,
        hardness: 0.70,
        aspectRatio: 1.0,
        angleRadians: 0.0,
      },
      spacingFraction: 0.08,
      baseOpacity: 0.85,
      baseFlow: 0.9,
      baseSizePx: 8,
      softness: 0.30,
      scatterAmplitude: 0.0,
      scatterX: true,
      scatterY: true,
      isAirbrushMode: false,
      sizeDynamics: {
        sensorInput: "pressure",
        curvePoints: [
          { inputValue: 0.0, outputValue: 0.3 },
          { inputValue: 1.0, outputValue: 1.0 },
        ],
        isEnabled: true,
      },
      opacityDynamics: {
        sensorInput: "pressure",
        curvePoints: [
          { inputValue: 0.0, outputValue: 0.2 },
          { inputValue: 1.0, outputValue: 1.0 },
        ],
        isEnabled: true,
      },
      flowDynamics: null,
      angleDynamics: null,
      scatterDynamics: null,
    },
    smoothingConfig: {
      ...DEFAULT_STROKE_SMOOTHING_CONFIG,
      mode: "movingAverage",
      movingAverage: {
        enabled: true,
        windowMs: 30,
        velocityMultiplier: 1.0,
      },
      pullString: {
        ...DEFAULT_PULL_STRING_CONFIG,
        enabled: false,
      },
    },
    tags: ["Pencils"],
  };
}

export function createDefaultSoftAirbrushPreset(): BrushPreset {
  return {
    presetId: "default-soft-airbrush",
    displayName: "Soft Airbrush",
    engineType: "pixelbrush",
    thumbnailPngData: null,
    engineParameters: {
      engineId: "pixelbrush",
      brushTip: {
        tipType: "generated",
        diameter: 64,
        hardness: 0.10,
        aspectRatio: 1.0,
        angleRadians: 0.0,
      },
      spacingFraction: 0.08,
      baseOpacity: 0.70,
      baseFlow: 0.60,
      baseSizePx: 64,
      softness: 0.85,
      scatterAmplitude: 0.0,
      scatterX: true,
      scatterY: true,
      isAirbrushMode: true,
      sizeDynamics: null,
      opacityDynamics: {
        sensorInput: "pressure",
        curvePoints: [
          { inputValue: 0.0, outputValue: 0.1 },
          { inputValue: 1.0, outputValue: 1.0 },
        ],
        isEnabled: true,
      },
      flowDynamics: null,
      angleDynamics: null,
      scatterDynamics: null,
    },
    smoothingConfig: {
      ...DEFAULT_STROKE_SMOOTHING_CONFIG,
      mode: "none",
      movingAverage: {
        enabled: false,
        windowMs: 60,
        velocityMultiplier: 1.0,
      },
      pullString: {
        ...DEFAULT_PULL_STRING_CONFIG,
        enabled: false,
      },
    },
    tags: ["Airbrush"],
  };
}

export function createDefaultCalligraphyPenPreset(): BrushPreset {
  return {
    presetId: "default-calligraphy-pen",
    displayName: "Calligraphy Pen",
    engineType: "pixelbrush",
    thumbnailPngData: null,
    engineParameters: {
      engineId: "pixelbrush",
      brushTip: {
        tipType: "generated",
        diameter: 28,
        hardness: 0.90,
        aspectRatio: 0.60,
        angleRadians: 0.785, // 45 degrees
      },
      spacingFraction: 0.08,
      baseOpacity: 1.0,
      baseFlow: 1.0,
      baseSizePx: 28,
      softness: 0.10,
      scatterAmplitude: 0.0,
      scatterX: true,
      scatterY: true,
      isAirbrushMode: false,
      sizeDynamics: {
        sensorInput: "pressure",
        curvePoints: [
          { inputValue: 0.0, outputValue: 0.1 },
          { inputValue: 1.0, outputValue: 1.0 },
        ],
        isEnabled: true,
      },
      opacityDynamics: null,
      flowDynamics: null,
      angleDynamics: null,
      scatterDynamics: null,
    },
    smoothingConfig: {
      ...DEFAULT_STROKE_SMOOTHING_CONFIG,
      mode: "streamline",
      movingAverage: {
        enabled: false,
        windowMs: 60,
        velocityMultiplier: 1.0,
      },
      pullString: {
        ...DEFAULT_PULL_STRING_CONFIG,
        enabled: true,
        maxStringLength: 36,
        velocityMultiplier: 1.5,
        catchUpSpeed: 0.35,
      },
    },
    tags: ["Inking"],
  };
}

export function createDefaultPresets(): BrushPreset[] {
  return [
    createDefaultStudioPenPreset(),
    createDefaultTechnicalPencilPreset(),
    createDefaultCalligraphyPenPreset(),
    createDefaultSoftAirbrushPreset(),
  ];
}


/**
 * Tip shape the native stamp must use: aspect ratio and angle (radians) of the active generated tip.
 * Predefined (image) tips and missing brushes fall back to the round, unrotated default.
 * Every native config write must carry these, or the Rust side resets the tip to round.
 */
export function nativeTipGeometry(brush: BrushPreset | null): { aspectRatio: number; angleRadians: number } {
  if (!brush || brush.engineParameters.engineId !== "pixelbrush") {
    return { aspectRatio: 1.0, angleRadians: 0.0 };
  }
  const tip = brush.engineParameters.brushTip;
  if (tip.tipType !== "generated") return { aspectRatio: 1.0, angleRadians: 0.0 };
  return { aspectRatio: tip.aspectRatio ?? 1.0, angleRadians: tip.angleRadians ?? 0.0 };
}

export class DrawingAppEngine implements IDrawingEngine {
  private canvasElement: HTMLCanvasElement | null = null;
  private ctx: CanvasRenderingContext2D | null = null;
  private rasterTarget: IRasterTarget;

  private loadedPresets: BrushPreset[] = [];
  private activeBrush: BrushPreset | null = null;

  private brushSize = 24;
  private brushOpacity = 1.0;
  private brushColor = { r: 30, g: 30, b: 30, a: 1.0 };
  private blendMode: BlendMode = "normal";

  private brushSoftness = 0.45;
  private brushSpacing = 0.08;
  private brushFlow = 1.0;
  private sizeByPressure = false;
  private opacityByPressure = false;
  private brushAntialias = true;

  private lastPoint: StrokePoint | null = null;
  private smoothingConfig: StrokeSmoothingConfig = { ...DEFAULT_STROKE_SMOOTHING_CONFIG };
  private movingAverageConfig: MovingAverageConfig = { ...DEFAULT_MOVING_AVERAGE_CONFIG };
  private pullStringConfig: PullStringConfig = { ...DEFAULT_PULL_STRING_CONFIG };
  /** Stabilizer the user set, per brush id. Restored from the library file at startup, then kept in session. */
  private rememberedStabilizers = new Map<string, StrokeSmoothingConfig>();
  private onStabilizerChangedListener: ((presetId: string, config: StrokeSmoothingConfig | null) => void) | null = null;

  /** Disk preset whose tip, dynamics and texture the native loader owns. Null when the TS sync owns them. */
  private nativeLoadedPresetId: string | null = null;
  /** Bumped on every brush pick. A load whose number is no longer current is superseded. */
  private nativeLoadSeq = 0;
  /** Native loads run one at a time, in pick order, so the last pick is the last one installed. */
  private nativeLoadQueue: Promise<void> = Promise.resolve();

  constructor(widthPx = DEFAULT_ARTWORK_WIDTH, heightPx = DEFAULT_ARTWORK_HEIGHT) {
    this.rasterTarget = new MemoryRasterBuffer(widthPx, heightPx);
    const defaults = createDefaultPresets();
    this.loadedPresets = [...defaults];
    this.activeBrush = defaults[0];
    this.applyPresetSmoothing(defaults[0]);
  }

  // --- Canvas Lifecycle ---

  public mountToCanvas(canvasElement: HTMLCanvasElement): void {
    this.canvasElement = canvasElement;
    this.ctx = canvasElement.getContext("2d", { willReadFrequently: true });
    this.rasterTarget = new Canvas2dRasterTarget(canvasElement);
    this.syncBrushConfigToRust();
    void globalWasmBrushBridge.initialize(canvasElement.width, canvasElement.height).then((success) => {
      if (success) {
        globalWasmBrushBridge.resizeCanvas(canvasElement.width, canvasElement.height, 0, 0, 0, 0);
        this.syncBrushConfigToRust();
      }
    });
  }

  public unmount(): void {
    this.canvasElement = null;
    this.ctx = null;
    this.rasterTarget = new MemoryRasterBuffer(DEFAULT_ARTWORK_WIDTH, DEFAULT_ARTWORK_HEIGHT);
  }

  // --- Brush Preset Management ---

  /** Receives the native loader's answer for each disk preset that was picked (`ignored`, `engineSupported`). */
  private onNativeLoadListener: ((presetId: string, result: BrushPresetLoadResult) => void) | null = null;

  public setOnNativeLoadListener(listener: ((presetId: string, result: BrushPresetLoadResult) => void) | null): void {
    this.onNativeLoadListener = listener;
  }

  private onPresetChangedListener: ((preset: BrushPreset) => void) | null = null;

  public setOnPresetChangedListener(listener: ((preset: BrushPreset) => void) | null): void {
    this.onPresetChangedListener = listener;
  }

  public addPreset(preset: BrushPreset): void {
    const existingIdx = this.loadedPresets.findIndex((p) => p.presetId === preset.presetId);
    if (existingIdx >= 0) {
      this.loadedPresets[existingIdx] = preset;
    } else {
      this.loadedPresets.push(preset);
    }
  }

  /**
   * Swaps the built-in presets for the ones saved on disk and activates `activeId`.
   * Presets added during this session are kept. With `null` only the list changes.
   */
  public useSavedPresets(saved: readonly BrushPreset[], activeId: string | null): void {
    if (saved.length === 0) return;
    const savedIds = new Set(saved.map((p) => p.presetId));
    // Drop built-ins, and session copies of brushes that now come from disk (else they show twice).
    const sessionPresets = this.loadedPresets.filter(
      (p) => !p.presetId.startsWith("default-") && !savedIds.has(p.presetId),
    );
    this.loadedPresets = [...saved, ...sessionPresets];
    if (activeId === null) return;
    this.setActiveBrush(saved.find((p) => p.presetId === activeId) ?? saved[0]);
  }

  public replacePreset(preset: BrushPreset): void {
    const existingIdx = this.loadedPresets.findIndex((p) => p.presetId === preset.presetId);
    if (existingIdx >= 0) {
      this.loadedPresets[existingIdx] = preset;
    } else {
      this.loadedPresets.push(preset);
    }
    if (this.activeBrush?.presetId === preset.presetId) {
      this.setActiveBrush(preset);
    }
  }

  public setActiveBrush(preset: BrushPreset): void {
    // If this preset exists in loadedPresets, use the persisted modified instance
    let existing = this.loadedPresets.find((p) => p.presetId === preset.presetId);
    if (!existing) {
      existing = preset;
      this.loadedPresets.push(preset);
    }
    const targetPreset = existing;

    this.activeBrush = targetPreset;
    this.smoothingConfig = targetPreset.smoothingConfig;

    if (targetPreset.engineParameters && targetPreset.engineParameters.engineId === "pixelbrush") {
      const p = targetPreset.engineParameters;
      if (typeof p.softness === "number") this.brushSoftness = p.softness;
      if (typeof p.spacingFraction === "number") this.brushSpacing = p.spacingFraction;
      if (typeof p.baseFlow === "number") this.brushFlow = p.baseFlow;
      if (typeof p.baseSizePx === "number") this.brushSize = p.baseSizePx;
      if (typeof p.baseOpacity === "number") this.brushOpacity = p.baseOpacity;
      // A preset without dynamics turns them off; keeping the previous brush's flags would leak.
      this.sizeByPressure = p.sizeDynamics?.isEnabled ?? false;
      this.opacityByPressure = p.opacityDynamics?.isEnabled ?? false;
    }

    this.applyPresetSmoothing(targetPreset);
    this.activatePresetNativeOwnership(targetPreset);

    this.syncBrushConfigToRust();
    this.syncPaintBlock();

    if (this.onPresetChangedListener) {
      this.onPresetChangedListener(targetPreset);
    }
  }

  /**
   * Gives a disk preset's tip, dynamics and texture to the native loader. Any other brush goes back to the TS sync,
   * and native dynamics from an earlier disk preset are cleared. Every call supersedes a load still in flight.
   */
  private activatePresetNativeOwnership(preset: BrushPreset): void {
    const seq = ++this.nativeLoadSeq;
    if (globalRustBrushBridge.isMutedNow) {
      // A muted window mirrors another window's brush. It must not write to the shared native engine.
      this.nativeLoadedPresetId = null;
      return;
    }
    if (!isDiskPresetId(preset.presetId)) {
      this.releaseNativeOwnership();
      return;
    }
    this.nativeLoadedPresetId = preset.presetId;
    this.nativeLoadQueue = this.nativeLoadQueue.then(() => this.runNativeLoad(preset.presetId, seq));
  }

  private async runNativeLoad(presetId: string, seq: number): Promise<void> {
    // Picked again before this load started: nothing was sent, so there is nothing to undo.
    if (seq !== this.nativeLoadSeq) return;
    const result = await globalRustBrushBridge.loadPreset(presetId);
    if (seq !== this.nativeLoadSeq) {
      // Picked again while loading. The native engine may now hold this preset's settings.
      // Restore the newer brush unless a newer disk preset is loading and will install its own.
      if (this.nativeLoadedPresetId === null) this.restoreTsBrushNative();
      return;
    }
    if (!result?.engineSupported) {
      if (result) this.onNativeLoadListener?.(presetId, result);
      // Unsupported or failed: keep the TS brush path, as before this loader existed.
      this.nativeLoadedPresetId = null;
      this.restoreTsBrushNative();
      return;
    }
    this.applyNativeLoadResult(presetId, result);
    // After the apply, so the listener sees the engine's brush as the file's copy.
    this.onNativeLoadListener?.(presetId, result);
  }

  /** Adopts the values the native engine now holds, so TS state and the engine agree. */
  private applyNativeLoadResult(presetId: string, result: BrushPresetLoadResult): void {
    this.brushSize = result.size;
    this.brushOpacity = result.opacity;
    this.brushFlow = result.flow;
    this.brushSoftness = result.softness;
    this.brushSpacing = result.spacing;
    this.syncActivePresetEngineParams({
      baseSizePx: result.size,
      baseOpacity: result.opacity,
      baseFlow: result.flow,
      softness: result.softness,
      spacingFraction: result.spacing,
      autoSpacing: result.autoSpacing ?? false,
      fixedSpacingFraction: result.fixedSpacing ?? result.spacing,
      autoSpacingCoeff: result.autoSpacingCoeff ?? result.spacing,
    });
    this.adoptNativeDynamics(result.dynamicsCurves);
    this.syncBrushConfigToRust();
    if (this.onPresetChangedListener && this.activeBrush?.presetId === presetId) {
      this.onPresetChangedListener(this.activeBrush);
    }
  }

  /**
   * Sets the Studio's dynamics after a disk preset loads. A brush the user already edited keeps its own
   * dynamics: they are written over the file's in the engine. Otherwise the file's curves become the Studio's.
   */
  private adoptNativeDynamics(curves: readonly PresetCurveDto[]): void {
    const current = this.activeBrush?.engineParameters;
    if (current?.engineId !== "pixelbrush") return;
    const keptDynamics = current.multiDynamics;
    const multiDynamics = keptDynamics ?? multiDynamicsFromPresetCurves(curves);
    if (keptDynamics) {
      for (const [param, property] of Object.entries(keptDynamics)) {
        if (property) this.pushNativeProperty(param, property);
      }
    }
    this.syncActivePresetEngineParams({ multiDynamics });
    this.sizeByPressure = isPropertyActive(multiDynamics.size);
    this.opacityByPressure = isPropertyActive(multiDynamics.opacity);
  }

  /** Writes one property's sensor mappings to the native engine. Other properties are not touched. */
  private pushNativeProperty(param: string, property: MultiDynamicsConfig): void {
    // A muted window mirrors another window's brush and must not write to the shared native engine.
    if (globalRustBrushBridge.isMutedNow) return;
    sendPropertyToBridge(globalRustBrushBridge, param, property);
  }

  /** Turns the size or opacity property on or off. A property with no curves has nothing to switch. */
  private setPropertyEnabled(param: "size" | "opacity", enabled: boolean): void {
    const current = this.activeBrush?.engineParameters;
    if (current?.engineId !== "pixelbrush") return;
    const property = current.multiDynamics?.[param];
    if (!property) return;
    const updated = { ...property, isEnabled: enabled };
    this.syncActivePresetEngineParams({ multiDynamics: { ...current.multiDynamics, [param]: updated } });
    if (this.nativeLoadedPresetId !== null) this.pushNativeProperty(param, updated);
  }

  /** True while a disk preset's dynamics and tip come from the native loader. */
  public hasNativeLoadedPreset(): boolean {
    return this.nativeLoadedPresetId !== null;
  }

  /** Stops the native loader from owning the brush. Clears its dynamics so they cannot apply twice. */
  private releaseNativeOwnership(): void {
    if (this.nativeLoadedPresetId === null) return;
    this.nativeLoadedPresetId = null;
    void globalRustBrushBridge.clearDynamics();
  }

  /**
   * An unsupported brush blocks native painting. Only the eraser lifts the block: it is a supported tool,
   * so the engine keeps the eraser usable. The block is not sent while this window mirrors another window.
   */
  private syncPaintBlock(): void {
    if (globalRustBrushBridge.isMutedNow) return;
    const blocked = this.activeBrush?.engineSupported === false && this.blendMode !== "erase";
    void globalRustBrushBridge.setPaintBlocked(blocked);
  }

  /** Clears native dynamics and re-sends the active brush through the TS sync. */
  private restoreTsBrushNative(): void {
    void globalRustBrushBridge.clearDynamics();
    this.syncBrushConfigToRust();
  }

  /** Receives every stabilizer the user sets, so it can be saved for that brush. */
  public setOnStabilizerChangedListener(listener: ((presetId: string, config: StrokeSmoothingConfig | null) => void) | null): void {
    this.onStabilizerChangedListener = listener;
  }

  /**
   * Sets the remembered stabilizer of one brush, or forgets it with `null` so the brush falls back to its file.
   * The listener is told either way, so the library file follows.
   */
  public setRememberedStabilizer(presetId: string, config: StrokeSmoothingConfig | null): void {
    if (config === null) {
      if (!this.rememberedStabilizers.delete(presetId)) return;
      this.onStabilizerChangedListener?.(presetId, null);
    } else {
      const normalized = normalizeStabilizerConfig(config);
      this.rememberedStabilizers.set(presetId, normalized);
      this.onStabilizerChangedListener?.(presetId, normalized);
    }
    if (this.activeBrush?.presetId === presetId) this.applyPresetSmoothing(this.activeBrush);
  }

  /** Loads the stabilizers saved for each brush. A stabilizer set in this session wins over the saved one. */
  public setRememberedStabilizers(record: Readonly<Record<string, StrokeSmoothingConfig>>): void {
    for (const [presetId, config] of Object.entries(record)) {
      if (!this.rememberedStabilizers.has(presetId)) this.rememberedStabilizers.set(presetId, normalizeStabilizerConfig(config));
    }
    if (this.activeBrush) this.applyPresetSmoothing(this.activeBrush);
  }

  /**
   * Each brush gets its own stabilizer: the one the user set for it, else the one its preset saved, else the
   * default. Always assigns all of it, so a brush never inherits the previous brush's stabilizer.
   */
  private applyPresetSmoothing(preset: BrushPreset): void {
    const remembered = this.rememberedStabilizers.get(preset.presetId);
    const savedRaw = remembered ?? (hasUserSavedSmoothing(preset.smoothingConfig) ? preset.smoothingConfig : null);
    if (savedRaw === null) {
      this.movingAverageConfig = { ...DEFAULT_MOVING_AVERAGE_CONFIG };
      this.pullStringConfig = { ...DEFAULT_PULL_STRING_CONFIG };
    } else {
      // Legacy entries run the one stabilizer their mode names; new entries keep both switches as saved.
      const saved = normalizeStabilizerConfig(savedRaw);
      this.movingAverageConfig = {
        ...DEFAULT_MOVING_AVERAGE_CONFIG,
        ...(savedRaw.movingAverage ?? { windowMs: savedRaw.movingAverageWindowMs ?? DEFAULT_MOVING_AVERAGE_CONFIG.windowMs }),
        enabled: saved.movingAverage?.enabled ?? false,
      };
      this.pullStringConfig = { ...DEFAULT_PULL_STRING_CONFIG, ...saved.pullString, enabled: saved.pullString?.enabled ?? false };
    }
    // The active brush must carry the resolved stabilizer too: the studio reads it when it opens.
    if (this.activeBrush === preset) {
      this.syncActivePresetSmoothing({ movingAverage: this.movingAverageConfig, pullString: this.pullStringConfig });
    }
  }

  public updateActivePreset(
    updates: Partial<PixelBrushParameters>,
    smoothing?: Partial<StrokeSmoothingConfig>
  ): void {
    if (!this.activeBrush) return;

    if (this.activeBrush.engineParameters.engineId === "pixelbrush") {
      const currentParams = this.activeBrush.engineParameters;
      const quickBefore = this.currentQuickState();
      if (this.nativeLoadedPresetId !== null && changesNativeReleasingField(currentParams, updates)) {
        this.releaseNativeOwnership();
      }
      const updatedParams: PixelBrushParameters = {
        ...currentParams,
        ...updates,
      };

      if (typeof updates.softness === "number") this.brushSoftness = updates.softness;
      if (typeof updates.spacingFraction === "number") this.brushSpacing = updates.spacingFraction;
      if (typeof updates.baseFlow === "number") this.brushFlow = updates.baseFlow;
      if (typeof updates.baseSizePx === "number") this.brushSize = updates.baseSizePx;
      if (typeof updates.baseOpacity === "number") this.brushOpacity = updates.baseOpacity;
      if (updates.sizeDynamics !== undefined) {
        this.sizeByPressure = updates.sizeDynamics ? updates.sizeDynamics.isEnabled : false;
      }
      if (updates.opacityDynamics !== undefined) {
        this.opacityByPressure = updates.opacityDynamics ? updates.opacityDynamics.isEnabled : false;
      }

      if (smoothing?.movingAverage) {
        this.movingAverageConfig = { ...smoothing.movingAverage };
      }
      if (smoothing?.pullString) {
        this.pullStringConfig = { ...smoothing.pullString };
      }

      const updatedSmoothing: StrokeSmoothingConfig = {
        ...this.activeBrush.smoothingConfig,
        ...(smoothing ?? {}),
        movingAverage: this.movingAverageConfig,
        pullString: this.pullStringConfig,
        mode: stabilizerModeFor(this.movingAverageConfig.enabled, this.pullStringConfig.enabled),
        independentSwitches: true,
      };

      const updatedPreset: BrushPreset = {
        ...this.activeBrush,
        engineParameters: updatedParams,
        smoothingConfig: updatedSmoothing,
      };

      this.activeBrush = updatedPreset;

      const idx = this.loadedPresets.findIndex((p) => p.presetId === updatedPreset.presetId);
      if (idx !== -1) {
        this.loadedPresets[idx] = updatedPreset;
      }

      this.syncBrushConfigToRust();
      this.sendQuickChanges(quickBefore);
    }
  }

  /** The four quick settings the Studio keeps as unsaved edits of a disk preset: size, opacity, flow, spacing. */
  private currentQuickState(): NativeQuickState {
    const params = this.activeBrush?.engineParameters;
    return {
      size: this.brushSize,
      opacity: this.brushOpacity,
      flow: this.brushFlow,
      spacing: this.brushSpacing,
      auto: params?.engineId === "pixelbrush" ? (params.autoSpacing ?? false) : false,
    };
  }

  /** The disk preset id whose quick settings go through Rust, or `null` for every other brush. */
  private nativeQuickPresetId(): string | null {
    if (this.nativeLoadedPresetId === null) return null;
    return this.activeBrush?.presetId === this.nativeLoadedPresetId ? this.nativeLoadedPresetId : null;
  }

  /**
   * Queues the quick settings that changed since `before` for Rust. Rust keeps them as unsaved edits and applies
   * them to the native engine; the UI then follows Rust's `brush-changed`. Other brushes send nothing here.
   */
  private sendQuickChanges(before: NativeQuickState): void {
    const presetId = this.nativeQuickPresetId();
    if (presetId === null) return;
    const after = this.currentQuickState();
    const changes: StudioQuickChange[] = [];
    if (after.size !== before.size) changes.push({ field: "size", value: after.size });
    if (after.opacity !== before.opacity) changes.push({ field: "opacity", value: after.opacity });
    if (after.flow !== before.flow) changes.push({ field: "flow", value: after.flow });
    if (after.spacing !== before.spacing || after.auto !== before.auto) {
      changes.push({ field: "spacing", value: after.spacing, auto: after.auto });
    }
    for (const change of changes) diskQuickSettings.enqueue(presetId, change);
  }

  /**
   * Shows the values Rust holds for the active disk preset. Local only: nothing is sent back, so the
   * native engine is not written twice and no echo is started.
   */
  public applyNativeQuickValues(values: QuickValues): void {
    if (!this.activeBrush || this.activeBrush.engineParameters.engineId !== "pixelbrush") return;
    if (values.size !== undefined) this.brushSize = values.size;
    if (values.opacity !== undefined) this.brushOpacity = values.opacity;
    if (values.flow !== undefined) this.brushFlow = values.flow;
    if (values.spacing !== undefined) this.brushSpacing = values.spacing.value;
    this.syncActivePresetEngineParams(quickValuesAsParams(values));
  }

  public getActiveBrush(): BrushPreset | null {
    return this.activeBrush;
  }

  public getLoadedPresets(): readonly BrushPreset[] {
    return this.loadedPresets;
  }

  // --- Active Stroke Drawing ---

  public beginStroke(point: StrokePoint): void {
    this.lastPoint = point;
    if (!this.ctx) return;

    if (globalWasmBrushBridge.ready) {
      globalWasmBrushBridge.beginStroke(point, this.ctx);
      return;
    }

    const ctx = this.ctx;
    ctx.save();
    ctx.globalCompositeOperation = this.blendMode === "erase" ? "destination-out" : "source-over";

    const rawP = typeof point.pressure === "number" ? point.pressure : 1.0;
    const pressure = Math.max(0.05, Math.min(1.0, rawP));
    const effectiveRadius = Math.max(1, (this.brushSize * pressure) / 2);

    ctx.fillStyle = `rgba(${this.brushColor.r}, ${this.brushColor.g}, ${this.brushColor.b}, ${this.brushOpacity * this.brushColor.a})`;
    ctx.beginPath();
    ctx.arc(point.canvasX, point.canvasY, effectiveRadius, 0, Math.PI * 2);
    ctx.fill();
    ctx.restore();
  }

  public extendStroke(point: StrokePoint): void {
    if (!this.lastPoint || !this.ctx) {
      this.beginStroke(point);
      return;
    }

    if (globalWasmBrushBridge.ready) {
      globalWasmBrushBridge.extendStroke(point, this.ctx);
      this.lastPoint = point;
      return;
    }

    const ctx = this.ctx;
    ctx.save();
    ctx.globalCompositeOperation = this.blendMode === "erase" ? "destination-out" : "source-over";

    const p1P = typeof this.lastPoint.pressure === "number" ? Math.max(0.05, this.lastPoint.pressure) : 1.0;
    const p2P = typeof point.pressure === "number" ? Math.max(0.05, point.pressure) : 1.0;
    const avgPressure = (p1P + p2P) / 2;
    const effectiveWidth = Math.max(1, this.brushSize * avgPressure);

    ctx.strokeStyle = `rgba(${this.brushColor.r}, ${this.brushColor.g}, ${this.brushColor.b}, ${this.brushOpacity * this.brushColor.a})`;
    ctx.lineWidth = effectiveWidth;
    ctx.lineCap = "round";
    ctx.lineJoin = "round";

    ctx.beginPath();
    ctx.moveTo(this.lastPoint.canvasX, this.lastPoint.canvasY);
    ctx.lineTo(point.canvasX, point.canvasY);
    ctx.stroke();
    ctx.restore();

    this.lastPoint = point;
  }

  public extendStrokeBatch(points: readonly StrokePoint[]): void {
    if (!this.ctx || points.length === 0) return;

    if (globalWasmBrushBridge.ready) {
      globalWasmBrushBridge.extendStrokeBatch(points, this.ctx);
      this.lastPoint = points[points.length - 1];
      return;
    }

    for (const point of points) {
      this.extendStroke(point);
    }
  }

  public endStroke(): void {
    if (globalWasmBrushBridge.ready && this.ctx) {
      globalWasmBrushBridge.finishStroke(this.ctx);
    }
    this.lastPoint = null;
  }

  private syncBrushConfigToRust(): void {
    const rgb = [
      this.brushColor.r,
      this.brushColor.g,
      this.brushColor.b,
      Math.round(this.brushColor.a * 255),
    ] as [number, number, number, number];
    const isErase = this.blendMode === "erase";

    // A disk preset's tip shape and pressure flags come from the native loader. Omitted fields keep the engine's value.
    const nativeOwned = this.nativeLoadedPresetId !== null;
    const { aspectRatio, angleRadians } = nativeTipGeometry(this.activeBrush);

    // A disk preset's size, spacing, opacity and flow are in the native engine already (quick settings go through
    // rust_studio_set), so they are not sent here. Omitted fields keep the engine's value.
    globalRustBrushBridge.setBrushConfig({
      diameter: nativeOwned ? undefined : this.brushSize,
      spacing: nativeOwned ? undefined : this.brushSpacing,
      softness: this.brushSoftness,
      color: rgb,
      opacity: nativeOwned ? undefined : this.brushOpacity,
      flow: nativeOwned ? undefined : this.brushFlow,
      size_by_pressure: nativeOwned ? undefined : this.sizeByPressure,
      opacity_by_pressure: nativeOwned ? undefined : this.opacityByPressure,
      is_erase: isErase,
      antialias: this.brushAntialias,
      blend_mode: this.blendMode,
      aspect_ratio: nativeOwned ? undefined : aspectRatio,
      angle_radians: nativeOwned ? undefined : angleRadians,
    });

    globalWasmBrushBridge.setBrushConfig({
      diameter: this.brushSize,
      spacing: this.brushSpacing,
      softness: this.brushSoftness,
      color: rgb,
      opacity: this.brushOpacity,
      flow: this.brushFlow,
      sizeByPressure: this.sizeByPressure,
      opacityByPressure: this.opacityByPressure,
      isErase,
      antialias: this.brushAntialias,
    });

    globalWasmBrushBridge.setBrushBlendMode(this.blendMode);
    void globalRustBrushBridge.setBrushBlendMode(this.blendMode);

    globalWasmBrushBridge.setMovingAverageConfig(this.movingAverageConfig);
    void globalRustBrushBridge.setMovingAverageConfig(this.movingAverageConfig);
    globalWasmBrushBridge.setPullStringConfig(this.pullStringConfig);
    void globalRustBrushBridge.setPullStringConfig(this.pullStringConfig);

    // Sync predefined tip vs generated tip. Skipped while the native loader owns the tip and texture.
    if (!nativeOwned && this.activeBrush && this.activeBrush.engineParameters.engineId === "pixelbrush") {
      const tip = this.activeBrush.engineParameters.brushTip;
      if (tip && tip.tipType === "predefined" && tip.imageData && tip.width > 0 && tip.height > 0) {
        const tipId = `tip-${this.activeBrush.presetId}`;
        const maskBytes = new Uint8Array(tip.imageData.buffer, tip.imageData.byteOffset, tip.imageData.byteLength);
        globalWasmBrushBridge.registerTipMask(tipId, "Tip", tip.width, tip.height, maskBytes, true);
        globalWasmBrushBridge.setBrushPredefinedTip(tipId, 1.0, 0.0);
        void globalRustBrushBridge.registerTipMask(tipId, "Tip", tip.width, tip.height, maskBytes, true);
        void globalRustBrushBridge.setActiveTip(tipId, 1.0, 0.0);
      } else {
        globalWasmBrushBridge.clearBrushPredefinedTip();
        void globalRustBrushBridge.setActiveTip(null);
      }

      // Sync grain texture if enabled
      const tex = this.activeBrush.engineParameters.grainTexture;
      if (tex && tex.bytes && tex.bytes.length > 0) {
        const patBytes = tex.bytes instanceof Uint8Array ? tex.bytes : new Uint8Array(tex.bytes);
        globalWasmBrushBridge.registerPatternGrayscale(tex.patternId, tex.name, tex.width, tex.height, patBytes);
        globalWasmBrushBridge.setBrushTextureResource(
          tex.patternId,
          tex.scale ?? 1.0,
          tex.mode ?? "multiply",
          tex.strength ?? 1.0,
          tex.invert ?? false,
          tex.brightness ?? 0.0,
          tex.contrast ?? 1.0,
          tex.byPressure ?? false
        );
        void globalRustBrushBridge.registerPatternGrayscale(tex.patternId, tex.name, tex.width, tex.height, patBytes);
        void globalRustBrushBridge.setActivePattern(
          tex.patternId,
          tex.scale ?? 1.0,
          tex.mode ?? "multiply",
          tex.strength ?? 1.0,
          tex.invert ?? false,
          tex.brightness ?? 0.0,
          tex.contrast ?? 1.0,
          tex.byPressure ?? false
        );
      } else {
        globalWasmBrushBridge.clearBrushTexture();
        void globalRustBrushBridge.setActivePattern(null);
      }
    }
  }

  private syncActivePresetEngineParams(updates: Partial<PixelBrushParameters>): void {
    if (!this.activeBrush || this.activeBrush.engineParameters.engineId !== "pixelbrush") return;
    const currentParams = this.activeBrush.engineParameters;
    const updatedParams: PixelBrushParameters = {
      ...currentParams,
      ...updates,
    };
    const updatedPreset: BrushPreset = {
      ...this.activeBrush,
      engineParameters: updatedParams,
    };
    this.activeBrush = updatedPreset;
    const idx = this.loadedPresets.findIndex((p) => p.presetId === updatedPreset.presetId);
    if (idx !== -1) {
      this.loadedPresets[idx] = updatedPreset;
    }
  }

  // --- Real-time Adjustments ---

  public setForegroundColor(r: number, g: number, b: number, a = 1.0): void {
    this.brushColor = { r, g, b, a };
    this.syncBrushConfigToRust();
  }

  public setBrushSize(sizePx: number): void {
    const quickBefore = this.currentQuickState();
    this.brushSize = Math.max(1, sizePx);
    this.syncActivePresetEngineParams({ baseSizePx: this.brushSize });
    this.syncBrushConfigToRust();
    this.sendQuickChanges(quickBefore);
  }

  public getBrushSize(): number {
    return this.brushSize;
  }

  public getSmoothedTip(): [number, number] | null {
    return globalWasmBrushBridge.getSmoothedTip();
  }

  public setBrushOpacity(opacityNormalized: number): void {
    const quickBefore = this.currentQuickState();
    this.brushOpacity = Math.max(0, Math.min(1, opacityNormalized));
    this.syncActivePresetEngineParams({ baseOpacity: this.brushOpacity });
    this.syncBrushConfigToRust();
    this.sendQuickChanges(quickBefore);
  }

  public setBlendMode(mode: BlendMode): void {
    this.blendMode = mode;
    this.syncBrushConfigToRust();
    this.syncPaintBlock();
  }

  public getBlendMode(): BlendMode {
    return this.blendMode;
  }

  public setSmoothingConfig(config: StrokeSmoothingConfig): void {
    this.smoothingConfig = config;
    if (config.pullString) {
      this.setPullStringConfig(config.pullString);
    }
  }

  public getSmoothingConfig(): StrokeSmoothingConfig {
    return {
      ...this.smoothingConfig,
      pullString: this.pullStringConfig,
    };
  }

  private syncActivePresetSmoothing(updates: Partial<StrokeSmoothingConfig>): void {
    if (!this.activeBrush) return;
    const current = this.activeBrush.smoothingConfig ?? { ...DEFAULT_STROKE_SMOOTHING_CONFIG };
    const movingAverage = updates.movingAverage ?? this.movingAverageConfig;
    const pullString = updates.pullString ?? this.pullStringConfig;
    const updatedSmoothing: StrokeSmoothingConfig = {
      ...current,
      ...updates,
      movingAverage,
      pullString,
      mode: stabilizerModeFor(movingAverage.enabled, pullString.enabled),
      independentSwitches: true,
    };
    const updatedPreset: BrushPreset = {
      ...this.activeBrush,
      smoothingConfig: updatedSmoothing,
    };
    this.activeBrush = updatedPreset;
    const idx = this.loadedPresets.findIndex((p) => p.presetId === updatedPreset.presetId);
    if (idx !== -1) {
      this.loadedPresets[idx] = updatedPreset;
    }
  }

  /** Saves the current stabilizer as the active brush's, and tells the listener so it is kept across restarts. */
  private rememberActiveStabilizer(): void {
    if (!this.activeBrush) return;
    const config: StrokeSmoothingConfig = {
      ...DEFAULT_STROKE_SMOOTHING_CONFIG,
      movingAverage: this.movingAverageConfig,
      pullString: this.pullStringConfig,
      mode: stabilizerModeFor(this.movingAverageConfig.enabled, this.pullStringConfig.enabled),
      independentSwitches: true,
    };
    this.rememberedStabilizers.set(this.activeBrush.presetId, config);
    this.onStabilizerChangedListener?.(this.activeBrush.presetId, config);
  }

  /** Sets moving average. Its switch is independent of pull string: both can run together. */
  public setMovingAverageConfig(config: MovingAverageConfig): void {
    this.movingAverageConfig = config;
    this.syncActivePresetSmoothing({ movingAverage: config, pullString: this.pullStringConfig });
    this.rememberActiveStabilizer();
    globalWasmBrushBridge.setMovingAverageConfig(config);
    void globalRustBrushBridge.setMovingAverageConfig(config);
    globalWasmBrushBridge.setPullStringConfig(this.pullStringConfig);
    void globalRustBrushBridge.setPullStringConfig(this.pullStringConfig);
  }

  public getMovingAverageConfig(): MovingAverageConfig {
    return this.movingAverageConfig;
  }

  /** Sets pull string. Its switch is independent of moving average: both can run together. */
  public setPullStringConfig(config: PullStringConfig): void {
    this.pullStringConfig = config;
    this.syncActivePresetSmoothing({ movingAverage: this.movingAverageConfig, pullString: config });
    this.rememberActiveStabilizer();
    globalWasmBrushBridge.setPullStringConfig(config);
    void globalRustBrushBridge.setPullStringConfig(config);
    globalWasmBrushBridge.setMovingAverageConfig(this.movingAverageConfig);
    void globalRustBrushBridge.setMovingAverageConfig(this.movingAverageConfig);
  }

  public getPullStringConfig(): PullStringConfig {
    return this.pullStringConfig;
  }

  public setSplineInterpolationMode(_mode: "catmullRom" | "midpoint"): void {}
  public getSplineInterpolationMode(): "catmullRom" | "midpoint" {
    return "midpoint";
  }

  public setBrushHardness(hardness: number): void {
    this.brushSoftness = Math.max(0, Math.min(1, 1.0 - hardness));
    this.syncActivePresetEngineParams({ softness: this.brushSoftness });
    this.syncBrushConfigToRust();
  }
  public getBrushHardness(): number {
    return 1.0 - this.brushSoftness;
  }
  public setBrushSoftness(softness: number): void {
    this.brushSoftness = Math.max(0, Math.min(1, softness));
    this.syncActivePresetEngineParams({ softness: this.brushSoftness });
    this.syncBrushConfigToRust();
  }
  public getBrushSoftness(): number {
    return this.brushSoftness;
  }
  public setBrushSpacing(spacingFraction: number): void {
    const quickBefore = this.currentQuickState();
    this.brushSpacing = Math.max(0.01, Math.min(10.0, spacingFraction));
    this.syncActivePresetEngineParams({ spacingFraction: this.brushSpacing });
    this.syncBrushConfigToRust();
    this.sendQuickChanges(quickBefore);
  }
  public getBrushSpacing(): number {
    return this.brushSpacing;
  }
  public setBrushFlow(flow: number): void {
    const quickBefore = this.currentQuickState();
    this.brushFlow = Math.max(0.0, Math.min(1.0, flow));
    this.syncActivePresetEngineParams({ baseFlow: this.brushFlow });
    this.syncBrushConfigToRust();
    this.sendQuickChanges(quickBefore);
  }
  public getBrushFlow(): number {
    return this.brushFlow;
  }
  public setBrushAspectRatio(_aspectRatio: number): void {}
  public getBrushAspectRatio(): number {
    return 1.0;
  }
  public setBrushAngle(_angleRadians: number): void {}
  public getBrushAngle(): number {
    return 0;
  }
  public setSizeDynamicsEnabled(enabled: boolean): void {
    this.sizeByPressure = enabled;
    this.setPropertyEnabled("size", enabled);
    if (this.activeBrush && this.activeBrush.engineParameters.engineId === "pixelbrush") {
      const current = this.activeBrush.engineParameters.sizeDynamics;
      this.syncActivePresetEngineParams({
        sizeDynamics: current
          ? { ...current, isEnabled: enabled }
          : { sensorInput: "pressure", curvePoints: [{ inputValue: 0, outputValue: 0.1 }, { inputValue: 1, outputValue: 1 }], isEnabled: enabled },
      });
    }
    this.syncBrushConfigToRust();
  }
  public getSizeDynamicsEnabled(): boolean {
    return this.sizeByPressure;
  }
  public setOpacityDynamicsEnabled(enabled: boolean): void {
    this.opacityByPressure = enabled;
    this.setPropertyEnabled("opacity", enabled);
    if (this.activeBrush && this.activeBrush.engineParameters.engineId === "pixelbrush") {
      const current = this.activeBrush.engineParameters.opacityDynamics;
      this.syncActivePresetEngineParams({
        opacityDynamics: current
          ? { ...current, isEnabled: enabled }
          : { sensorInput: "pressure", curvePoints: [{ inputValue: 0, outputValue: 0.1 }, { inputValue: 1, outputValue: 1 }], isEnabled: enabled },
      });
    }
    this.syncBrushConfigToRust();
  }
  public getOpacityDynamicsEnabled(): boolean {
    return this.opacityByPressure;
  }

  public setAntialias(enabled: boolean): void {
    this.brushAntialias = enabled;
    this.syncBrushConfigToRust();
  }
  public getAntialias(): boolean {
    return this.brushAntialias;
  }

  private pressureLut: Float32Array | null = null;

  /** Fewer than two points means no Studio curve: the native LUT is cleared with an empty array. */
  public setPressureCurve(points: readonly CurvePoint[]): void {
    this.pressureLut = points.length >= 2 ? generateCurveLookupTable256(points) : null;
    globalRustBrushBridge.setPressureLut(this.pressureLut ?? []);
    if (this.pressureLut) globalWasmBrushBridge.setPressureLut(this.pressureLut);
  }

  public getPressureLut(): Float32Array | null {
    return this.pressureLut;
  }

  public setCanvasSize(widthPx: number, heightPx: number): void {
    if (this.canvasElement) {
      this.canvasElement.width = widthPx;
      this.canvasElement.height = heightPx;
    }
    globalWasmBrushBridge.resizeCanvas(widthPx, heightPx, 0, 0, 0, 0);
  }

  public clearCanvas(): void {
    if (this.ctx && this.canvasElement) {
      this.ctx.clearRect(0, 0, this.canvasElement.width, this.canvasElement.height);
    }
    globalWasmBrushBridge.clear(0, 0, 0, 0);
    globalRustBrushBridge.clearCanvas();
  }

  public getRasterTarget(): IRasterTarget {
    return this.rasterTarget;
  }
}
