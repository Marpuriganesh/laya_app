import { useState, useCallback, useMemo, useRef, useEffect } from "react";
import type {
  BrushPreset,
  StrokeSmoothingConfig,
  PixelBrushParameters,
  BrushTextureConfig,
  BrushTip,
  PredefinedBrushTip,
  GeneratedBrushTip,
} from "@/types/brush";
import { DEFAULT_STROKE_SMOOTHING_CONFIG, effectivePressureSmoothing } from "@/types/brush";
import type { CurvePoint } from "@/engine/math/dynamics_curve";
import { createLinearCurve } from "@/engine/math/dynamics_curve";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { useBrushStore } from "@/ui/stores/brush_store";
import { applyStudioDraft } from "@/ui/stores/studio_draft_apply";
import type { BrushStudioCategoryId } from "@/ui/components/brush_studio/BrushStudioTypes";

/**
 * Deep-clones a BrushPreset preserving typed arrays (Uint8Array / Uint8ClampedArray)
 * in predefined tip masks and grain textures.
 */
export function deepClonePreset(preset: BrushPreset): BrushPreset {
  const cloned: BrushPreset = {
    presetId: preset.presetId,
    displayName: preset.displayName,
    engineType: preset.engineType,
    thumbnailPngData: preset.thumbnailPngData ? new Uint8Array(preset.thumbnailPngData) : null,
    tags: [...preset.tags],
    smoothingConfig: {
      ...preset.smoothingConfig,
      movingAverage: preset.smoothingConfig.movingAverage
        ? { ...preset.smoothingConfig.movingAverage }
        : undefined,
      pullString: preset.smoothingConfig.pullString
        ? { ...preset.smoothingConfig.pullString }
        : undefined,
    },
    engineParameters: cloneEngineParams(preset.engineParameters),
  };
  return cloned;
}

function cloneEngineParams(params: BrushPreset["engineParameters"]): BrushPreset["engineParameters"] {
  if (params.engineId === "pixelbrush") {
    let clonedTip: BrushTip = params.brushTip;
    if (params.brushTip.tipType === "predefined") {
      const pre = params.brushTip as PredefinedBrushTip;
      clonedTip = {
        tipType: "predefined",
        imageData: new Uint8ClampedArray(pre.imageData),
        width: pre.width,
        height: pre.height,
      };
    } else if (params.brushTip.tipType === "generated") {
      const gen = params.brushTip as GeneratedBrushTip;
      clonedTip = { ...gen };
    }

    let clonedTexture: BrushTextureConfig | null = null;
    if (params.grainTexture) {
      clonedTexture = {
        ...params.grainTexture,
        bytes: new Uint8Array(params.grainTexture.bytes),
      };
    }

    return {
      ...params,
      brushTip: clonedTip,
      grainTexture: clonedTexture,
      sizeDynamics: params.sizeDynamics ? JSON.parse(JSON.stringify(params.sizeDynamics)) : null,
      opacityDynamics: params.opacityDynamics ? JSON.parse(JSON.stringify(params.opacityDynamics)) : null,
      flowDynamics: params.flowDynamics ? JSON.parse(JSON.stringify(params.flowDynamics)) : null,
      angleDynamics: params.angleDynamics ? JSON.parse(JSON.stringify(params.angleDynamics)) : null,
      scatterDynamics: params.scatterDynamics ? JSON.parse(JSON.stringify(params.scatterDynamics)) : null,
      multiDynamics: params.multiDynamics ? JSON.parse(JSON.stringify(params.multiDynamics)) : undefined,
    };
  }

  // Fallback for colorsmudge or mypaint
  return JSON.parse(JSON.stringify(params));
}

/** A brush the studio edits: the preset plus its stroke smoothing and pressure curve. */
export interface StudioDraft {
  preset: BrushPreset;
  smoothing: StrokeSmoothingConfig;
  pressureCurve: CurvePoint[];
}

/** Pushes a draft into the live brush. Attached studios apply locally, detached ones send to the main window. */
export type StudioApplyFn = (
  preset: BrushPreset,
  smoothing: StrokeSmoothingConfig,
  pressureCurve: CurvePoint[]
) => void;

/** Size and opacity the main window changed while a detached studio is open. */
export interface StudioExternalLevels {
  brushSize?: number;
  brushOpacity?: number;
}

export interface UseBrushStudioDraftOptions {
  applyDraft?: StudioApplyFn;
  externalLevels?: StudioExternalLevels | null;
}

export interface UseBrushStudioDraftReturn {
  initialPreset: BrushPreset;
  draftPreset: BrushPreset;
  draftSmoothing: StrokeSmoothingConfig;
  draftPressureCurve: CurvePoint[];
  isDirty: boolean;
  selectedCategory: BrushStudioCategoryId;
  setSelectedCategory: (cat: BrushStudioCategoryId) => void;
  updateDraftEngineParams: (params: Partial<PixelBrushParameters>) => void;
  updateDraftSmoothing: (smoothing: Partial<StrokeSmoothingConfig>) => void;
  updateDraftPressureCurve: (curve: CurvePoint[]) => void;
  updateDraftMetadata: (meta: { displayName?: string; tags?: string[] }) => void;
  revertToInitial: () => void;
  /** Makes the current draft the baseline, after it was written to the brush file. */
  markSaved: () => void;
}

/** Brush used when no source preset is given. */
function buildFallbackPreset(): BrushPreset {
  return {
    presetId: "fallback-brush",
    displayName: "Basic Brush",
    engineType: "pixelbrush" as const,
    thumbnailPngData: null,
    tags: ["Basic"],
    smoothingConfig: DEFAULT_STROKE_SMOOTHING_CONFIG,
    engineParameters: {
      engineId: "pixelbrush" as const,
      brushTip: {
        tipType: "generated",
        diameter: 32,
        hardness: 0.8,
        aspectRatio: 1.0,
        angleRadians: 0,
      },
      spacingFraction: 0.1,
      baseOpacity: 1.0,
      baseFlow: 1.0,
      baseSizePx: 32,
      softness: 0.2,
      scatterAmplitude: 0,
      scatterX: true,
      scatterY: true,
      isAirbrushMode: false,
      sizeDynamics: null,
      opacityDynamics: null,
      flowDynamics: null,
      angleDynamics: null,
      scatterDynamics: null,
    },
  };
}

/** Smoothing with every field present, so the studio controls always have values. */
function buildOpeningSmoothing(preset: BrushPreset): StrokeSmoothingConfig {
  const source = preset.smoothingConfig;
  return {
    ...DEFAULT_STROKE_SMOOTHING_CONFIG,
    ...source,
    movingAverage: {
      ...(DEFAULT_STROKE_SMOOTHING_CONFIG.movingAverage ?? { enabled: false, windowMs: 100, velocityMultiplier: 1.5 }),
      ...(source.movingAverage ?? {}),
    },
    pullString: {
      ...(DEFAULT_STROKE_SMOOTHING_CONFIG.pullString ?? {
        enabled: false,
        maxStringLength: 36,
        velocityMultiplier: 1.5,
        catchUpSpeed: 0.35,
        baseDeadzone: 0.0,
        connectToTipOnRelease: false,
        pressureSmoothing: 0,
      }),
      ...(source.pullString ?? {}),
      pressureSmoothing: effectivePressureSmoothing(source.pullString?.pressureSmoothing),
    },
  };
}

/** The main window's pressure curve, or a linear one when none is stored. */
function buildOpeningCurve(): CurvePoint[] {
  const stored = useBrushStore.getState().globalPressureCurve;
  return stored && stored.length >= 2 ? [...stored] : createLinearCurve();
}

/** The brush as it is when the studio opens: the baseline Cancel and Reset return to. */
export function buildOpeningDraft(sourcePreset: BrushPreset): StudioDraft {
  return {
    preset: deepClonePreset(sourcePreset),
    smoothing: buildOpeningSmoothing(sourcePreset),
    pressureCurve: buildOpeningCurve(),
  };
}

/** Independent copy of a draft, so editing one never changes the baseline. */
export function cloneDraft(draft: StudioDraft): StudioDraft {
  return {
    preset: deepClonePreset(draft.preset),
    smoothing: JSON.parse(JSON.stringify(draft.smoothing)),
    pressureCurve: [...draft.pressureCurve],
  };
}

/** Two drafts are the same brush when their settings match (thumbnail bytes are ignored). */
export function isSameDraft(a: StudioDraft, b: StudioDraft): boolean {
  return (
    JSON.stringify([a.preset.displayName, a.preset.tags, a.preset.engineParameters, a.smoothing, a.pressureCurve]) ===
    JSON.stringify([b.preset.displayName, b.preset.tags, b.preset.engineParameters, b.smoothing, b.pressureCurve])
  );
}

/** Returns the draft with new pixel-brush parameters; other engines are left as they are. */
export function withEngineParams(draft: StudioDraft, updates: Partial<PixelBrushParameters>): StudioDraft {
  const params = draft.preset.engineParameters;
  if (params.engineId !== "pixelbrush") return draft;
  return { ...draft, preset: { ...draft.preset, engineParameters: { ...params, ...updates } } };
}

/**
 * Mode after an `enabled` toggle: ticking a stabilizer makes it the active mode,
 * unticking the active one falls back to "none". Other toggles leave the mode alone.
 */
function modeAfterToggle(
  prevMode: StrokeSmoothingConfig["mode"],
  stabilizer: "streamline" | "movingAverage",
  enabled: boolean | undefined
): StrokeSmoothingConfig["mode"] {
  if (enabled === undefined) return prevMode;
  if (enabled) return stabilizer;
  return prevMode === stabilizer ? "none" : prevMode;
}

/**
 * Returns the draft with smoothing updates merged into its nested move-average and pull-string settings.
 * The mode is the source of truth for which stabilizer is on, so the `enabled` flags follow it.
 */
export function withSmoothing(draft: StudioDraft, updates: Partial<StrokeSmoothingConfig>): StudioDraft {
  const prev = draft.smoothing;
  const mode = modeAfterToggle(
    modeAfterToggle(prev.mode, "streamline", updates.pullString?.enabled),
    "movingAverage",
    updates.movingAverage?.enabled
  );
  const smoothing: StrokeSmoothingConfig = {
    ...prev,
    ...updates,
    mode,
    movingAverage: {
      ...(prev.movingAverage ?? DEFAULT_STROKE_SMOOTHING_CONFIG.movingAverage!),
      ...updates.movingAverage,
      enabled: mode === "movingAverage",
    },
    pullString: {
      ...(prev.pullString ?? DEFAULT_STROKE_SMOOTHING_CONFIG.pullString!),
      ...updates.pullString,
      enabled: mode === "streamline",
    },
  };
  return { ...draft, smoothing };
}

export function withPressureCurve(draft: StudioDraft, curve: CurvePoint[]): StudioDraft {
  return { ...draft, pressureCurve: [...curve] };
}

export function withMetadata(draft: StudioDraft, meta: { displayName?: string; tags?: string[] }): StudioDraft {
  return {
    ...draft,
    preset: {
      ...draft.preset,
      displayName: meta.displayName ?? draft.preset.displayName,
      tags: meta.tags ? [...meta.tags] : draft.preset.tags,
    },
  };
}

/** Takes size and opacity the main window changed, so the draft does not send a stale value back. */
export function withExternalLevels(draft: StudioDraft, levels: StudioExternalLevels): StudioDraft {
  const params = draft.preset.engineParameters;
  if (params.engineId !== "pixelbrush") return draft;
  const engineParameters = {
    ...params,
    ...(levels.brushSize !== undefined ? { baseSizePx: levels.brushSize } : {}),
    ...(levels.brushOpacity !== undefined ? { baseOpacity: levels.brushOpacity } : {}),
  };
  return { ...draft, preset: { ...draft.preset, engineParameters } };
}

/**
 * Isolated brush editing with live apply: every change is pushed to the live brush immediately.
 * The opening brush is kept as the baseline, so Reset and Cancel can restore it.
 */
export function useBrushStudioDraft(
  sourcePreset?: BrushPreset | null,
  options: UseBrushStudioDraftOptions = {}
): UseBrushStudioDraftReturn {
  const { applyDraft = applyStudioDraft, externalLevels = null } = options;

  const activePreset = useMemo<BrushPreset>(() => {
    return sourcePreset ?? globalDrawingEngine.getActiveBrush?.() ?? buildFallbackPreset();
  }, [sourcePreset]);

  // The baseline lives in state for rendering and in a ref for event handlers; both change together.
  const [baseline, setBaselineState] = useState<StudioDraft>(() => buildOpeningDraft(activePreset));
  const baselineRef = useRef<StudioDraft>(baseline);
  const [draft, setDraftState] = useState<StudioDraft>(() => cloneDraft(baseline));
  const draftRef = useRef<StudioDraft>(draft);
  const [selectedCategory, setSelectedCategory] = useState<BrushStudioCategoryId>("stroke_path");
  const isDirty = useMemo(() => !isSameDraft(draft, baseline), [draft, baseline]);

  /** Stores the draft in state without touching the live brush. */
  const storeDraft = useCallback((next: StudioDraft) => {
    draftRef.current = next;
    setDraftState(next);
  }, []);

  /** Stores the draft and applies it to the live brush at once. Unchanged drafts apply nothing. */
  const commitDraft = useCallback(
    (next: StudioDraft) => {
      if (next === draftRef.current) return;
      storeDraft(next);
      applyDraft(next.preset, next.smoothing, next.pressureCurve);
    },
    [applyDraft, storeDraft]
  );

  /** Builds the next draft from the latest one (the ref is current even within one event). */
  const updateDraft = useCallback(
    (change: (current: StudioDraft) => StudioDraft) => commitDraft(change(draftRef.current)),
    [commitDraft]
  );

  useEffect(() => {
    if (!externalLevels) return;
    const nextBaseline = withExternalLevels(baselineRef.current, externalLevels);
    baselineRef.current = nextBaseline;
    setBaselineState(nextBaseline);
    storeDraft(withExternalLevels(draftRef.current, externalLevels));
  }, [externalLevels, storeDraft]);

  const updateDraftEngineParams = useCallback(
    (updates: Partial<PixelBrushParameters>) => updateDraft((d) => withEngineParams(d, updates)),
    [updateDraft]
  );

  const updateDraftSmoothing = useCallback(
    (updates: Partial<StrokeSmoothingConfig>) => updateDraft((d) => withSmoothing(d, updates)),
    [updateDraft]
  );

  const updateDraftPressureCurve = useCallback(
    (curve: CurvePoint[]) => updateDraft((d) => withPressureCurve(d, curve)),
    [updateDraft]
  );

  const updateDraftMetadata = useCallback(
    (meta: { displayName?: string; tags?: string[] }) => updateDraft((d) => withMetadata(d, meta)),
    [updateDraft]
  );

  const revertToInitial = useCallback(() => {
    commitDraft(cloneDraft(baselineRef.current));
  }, [commitDraft]);

  /** After a save, the draft is the file's brush: Cancel and Reset return to it, not to the opening brush. */
  const markSaved = useCallback(() => {
    const saved = cloneDraft(draftRef.current);
    baselineRef.current = saved;
    setBaselineState(saved);
  }, []);

  return {
    initialPreset: baseline.preset,
    draftPreset: draft.preset,
    draftSmoothing: draft.smoothing,
    draftPressureCurve: draft.pressureCurve,
    isDirty,
    selectedCategory,
    setSelectedCategory,
    updateDraftEngineParams,
    updateDraftSmoothing,
    updateDraftPressureCurve,
    updateDraftMetadata,
    revertToInitial,
    markSaved,
  };
}
