/**
 * Applies a Brush Studio draft to the live brush of this window.
 * Used by the studio's own "Done" and by the main window when a detached studio sends its draft.
 */

import { normalizeStabilizerConfig, type BrushPreset, type StrokeSmoothingConfig } from "@/types/brush";
import type { CurvePoint } from "@/engine/math/dynamics_curve";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { globalWasmBrushBridge } from "@/engine/wasm/wasm_brush_bridge";
import { useBrushStore } from "@/ui/stores/brush_store";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";

/** Pushes the draft's pixel-brush parameters into the engine and the stores. */
function applyEngineParams(draftPreset: BrushPreset, draftSmoothing: StrokeSmoothingConfig): void {
  if (draftPreset.engineParameters.engineId !== "pixelbrush") return;
  const params = draftPreset.engineParameters;

  // Normalized first: the engine derives its mode from the stabilizer flags, so they must match the draft's mode.
  globalDrawingEngine.updateActivePreset?.(params, normalizeStabilizerConfig(draftSmoothing));

  // Size and opacity go through the document store: it updates the engine and the brush store.
  if (typeof params.baseSizePx === "number") {
    useDocumentStore.getState().setBrushSize(params.baseSizePx);
  }
  if (typeof params.baseOpacity === "number") {
    useDocumentStore.getState().setBrushOpacity(params.baseOpacity);
  }
  if (typeof params.softness === "number") {
    globalDrawingEngine.setBrushSoftness?.(params.softness);
  }
  if (typeof params.spacingFraction === "number") {
    globalDrawingEngine.setBrushSpacing?.(params.spacingFraction);
  }
  if (typeof params.baseFlow === "number") {
    globalDrawingEngine.setBrushFlow?.(params.baseFlow);
  }

  globalWasmBrushBridge.setBrushConfig({
    diameter: params.baseSizePx,
    softness: params.softness,
    spacing: params.spacingFraction,
    flow: params.baseFlow,
    opacity: params.baseOpacity,
  });

  // The native brush config is not written here: updateActivePreset above re-syncs it from the
  // engine, which sends the active tip's aspect and angle. A second partial write would reset the tip.
}

/** Pushes the draft's stroke smoothing and pressure curve into the engine and the stores. */
function applySmoothingAndCurve(
  draftSmoothingRaw: StrokeSmoothingConfig,
  draftPressureCurve: CurvePoint[]
): void {
  // Only the draft's selected mode is enabled. Moving average goes first so pull string can then take over.
  const draftSmoothing = normalizeStabilizerConfig(draftSmoothingRaw);
  globalDrawingEngine.setMovingAverageConfig?.(draftSmoothing.movingAverage!);
  useBrushStore.getState().setMovingAverageConfig(draftSmoothing.movingAverage!);
  globalDrawingEngine.setPullStringConfig?.(draftSmoothing.pullString!);
  useBrushStore.getState().setPullStringConfig(draftSmoothing.pullString!);
  if (draftPressureCurve.length >= 2) {
    globalDrawingEngine.setPressureCurve?.(draftPressureCurve);
    useBrushStore.getState().setGlobalPressureCurve(draftPressureCurve);
  }
}

/**
 * Makes the draft the live brush of this window: engine, brush store and document store.
 * Only pixel brushes are applied; other engines are ignored.
 */
export function applyStudioDraft(
  draftPreset: BrushPreset,
  draftSmoothing: StrokeSmoothingConfig,
  draftPressureCurve: CurvePoint[]
): void {
  if (draftPreset.engineParameters.engineId !== "pixelbrush") return;
  applyEngineParams(draftPreset, draftSmoothing);
  applySmoothingAndCurve(draftSmoothing, draftPressureCurve);

  // Overwrite preset in brush store
  useBrushStore.getState().overwriteActivePreset();
  useBrushStore.getState().bumpBrushSettingsRevision();
  useDocumentStore.getState().bumpBrushSettingsRevision();
}
