/**
 * Pure drag and step math for the left rail sliders (Brush size, Opacity).
 * No DOM access here, so every rule can be unit tested.
 */
import { MIN_BRUSH_SIZE, MAX_BRUSH_SIZE } from "@/ui/components/slider_utils";

/** Fine-adjust zones: horizontal distance (px) from the track edge. */
export const FINE_NEAR_ZONE_PX = 24;
export const FINE_FAR_ZONE_PX = 64;
/** Movement multipliers per zone. Applied to the vertical delta, never to the absolute position. */
export const FINE_SPEED_NEAR = 1;
export const FINE_SPEED_FAR = 1 / 2;
export const FINE_SPEED_FARTHEST = 1 / 4;

/** Largest size dab in the popout preview; the guide ring is sized to fit it. */
export const PREVIEW_MAX_DIAMETER_PX = 72;
export const OPACITY_MIN_PERCENT = 1;
export const OPACITY_MAX_PERCENT = 100;

function clamp01(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(1, value));
}

/** Returns 0 for NaN, infinity, and negative values. */
function nonNegative(value: number): number {
  return Number.isFinite(value) && value > 0 ? value : 0;
}

/**
 * Speed multiplier from how far the pointer is sideways from the track.
 * Near zone = 1x, far zone = 1/2, farthest = 1/4. Boundaries are inclusive on the near side.
 */
export function fineSpeedFactor(horizontalDistancePx: number): number {
  const distance = nonNegative(horizontalDistancePx);
  if (distance <= FINE_NEAR_ZONE_PX) return FINE_SPEED_NEAR;
  if (distance <= FINE_FAR_ZONE_PX) return FINE_SPEED_FAR;
  return FINE_SPEED_FARTHEST;
}

/**
 * Sideways distance from the track's edge. Zero while the pointer is over the track,
 * so the near zone covers the track and a small margin around it.
 */
export function horizontalDistanceFromTrack(
  clientX: number,
  trackCenterX: number,
  trackHalfWidthPx: number
): number {
  return nonNegative(Math.abs(clientX - trackCenterX) - trackHalfWidthPx);
}

/**
 * Next normalized slider position (0..1) after one pointer move.
 * The vertical delta (positive = up) is scaled by the zone speed and added to the
 * previous position, so changing zones never makes the value jump.
 * A zero-height track or a non-finite delta leaves the position unchanged.
 */
export function nextRatioFromDrag(
  previousRatio: number,
  deltaUpPx: number,
  trackHeightPx: number,
  horizontalDistancePx: number
): number {
  const start = clamp01(previousRatio);
  if (!(trackHeightPx > 0) || !Number.isFinite(deltaUpPx)) return start;
  const factor = fineSpeedFactor(horizontalDistancePx);
  return clamp01(start + (deltaUpPx * factor) / trackHeightPx);
}

/**
 * Absolute position (0..1) of a pointer on a track, bottom = 0, top = 1.
 * Used once on pointer down, before relative drag math takes over.
 */
export function ratioFromPointerY(clientY: number, trackTopPx: number, trackHeightPx: number): number {
  if (!(trackHeightPx > 0)) return 0;
  return clamp01(1 - (clientY - trackTopPx) / trackHeightPx);
}

/** Steps the brush size by whole pixels, clamped to [MIN_BRUSH_SIZE, MAX_BRUSH_SIZE]. */
export function stepBrushSize(size: number, deltaPx: number): number {
  const current = Number.isFinite(size) ? Math.round(size) : MIN_BRUSH_SIZE;
  const next = current + Math.round(Number.isFinite(deltaPx) ? deltaPx : 0);
  return Math.max(MIN_BRUSH_SIZE, Math.min(MAX_BRUSH_SIZE, next));
}

/**
 * Steps opacity (0..1) by whole percent, clamped to [1%, 100%].
 * Works in whole percent so repeated steps never drift from the 1% grid.
 */
export function stepOpacity(opacity: number, deltaPercent: number): number {
  const currentPercent = Math.round(clamp01(opacity) * 100);
  const delta = Number.isFinite(deltaPercent) ? Math.round(deltaPercent) : 0;
  const nextPercent = Math.max(OPACITY_MIN_PERCENT, Math.min(OPACITY_MAX_PERCENT, currentPercent + delta));
  return nextPercent / 100;
}

/** Diameter of the size preview in px: follows the brush size, capped to fit the guide ring. */
export function previewDiameterPx(brushSize: number): number {
  const size = Number.isFinite(brushSize) ? brushSize : MIN_BRUSH_SIZE;
  return Math.max(MIN_BRUSH_SIZE, Math.min(PREVIEW_MAX_DIAMETER_PX, size));
}
