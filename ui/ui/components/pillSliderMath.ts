/**
 * Pure helpers for PillSlider (Layers panel only).
 */

/**
 * Maps value in [min, max] to a fill fraction in [0, 1].
 * Out-of-range values are clamped; a degenerate range (max <= min) or NaN gives 0.
 */
export function sliderFraction(value: number, min: number, max: number): number {
  if (!(max > min) || Number.isNaN(value)) return 0;
  const raw = (value - min) / (max - min);
  return Math.max(0, Math.min(1, raw));
}

/** Formats an opacity in [0, 1] as a whole percentage, e.g. 0.8 -> "80%". */
export function percentLabel(opacity: number): string {
  const clamped = Math.max(0, Math.min(1, opacity));
  return `${Math.round(clamped * 100)}%`;
}
