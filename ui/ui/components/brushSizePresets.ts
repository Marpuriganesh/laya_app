/**
 * Brush size presets for the size popout. Pure data rules plus localStorage load/save.
 * Values are whole px inside [MIN_BRUSH_SIZE, MAX_BRUSH_SIZE], unique, ascending, at most MAX_SIZE_PRESETS.
 */
import { MIN_BRUSH_SIZE, MAX_BRUSH_SIZE } from "@/ui/components/slider_utils";

export const STORAGE_KEY_SIZE_PRESETS = "sketch-brush-size-presets";
export const DEFAULT_SIZE_PRESETS: readonly number[] = [4, 12, 24, 48];
export const MAX_SIZE_PRESETS = 8;

/** Turns one raw value into a valid px size, or null when it is not a finite number. */
function toValidSize(value: unknown): number | null {
  if (typeof value !== "number" || !Number.isFinite(value)) return null;
  return Math.max(MIN_BRUSH_SIZE, Math.min(MAX_BRUSH_SIZE, Math.round(value)));
}

/**
 * Cleans a list of sizes: drops invalid entries, rounds and clamps the rest,
 * removes duplicates, sorts ascending, and keeps at most MAX_SIZE_PRESETS.
 */
export function normalizeSizePresets(values: readonly unknown[]): number[] {
  const sizes = new Set<number>();
  for (const value of values) {
    const size = toValidSize(value);
    if (size !== null) sizes.add(size);
  }
  return [...sizes].sort((a, b) => a - b).slice(0, MAX_SIZE_PRESETS);
}

/**
 * Parses the stored JSON string. Missing, unreadable, or non-array data falls back to the defaults.
 * An empty array is a valid choice (the user removed every preset). A non-empty array with no valid
 * numbers is treated as corrupt and also falls back to the defaults.
 */
export function parseStoredSizePresets(raw: string | null): number[] {
  if (raw === null) return [...DEFAULT_SIZE_PRESETS];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [...DEFAULT_SIZE_PRESETS];
  }
  if (!Array.isArray(parsed)) return [...DEFAULT_SIZE_PRESETS];
  if (parsed.length === 0) return [];
  const cleaned = normalizeSizePresets(parsed);
  return cleaned.length > 0 ? cleaned : [...DEFAULT_SIZE_PRESETS];
}

/** Adds the current size. No-op for invalid sizes, duplicates, or when the list is full. */
export function addSizePreset(presets: readonly number[], size: number): number[] {
  const valid = toValidSize(size);
  if (valid === null || presets.length >= MAX_SIZE_PRESETS) return normalizeSizePresets(presets);
  return normalizeSizePresets([...presets, valid]);
}

/** Removes every preset equal to the given size. */
export function removeSizePreset(presets: readonly number[], size: number): number[] {
  return normalizeSizePresets(presets.filter((preset) => preset !== size));
}

/** Reads presets from localStorage. Storage errors (private mode, disabled) fall back to defaults. */
export function loadSizePresets(): number[] {
  try {
    return parseStoredSizePresets(localStorage.getItem(STORAGE_KEY_SIZE_PRESETS));
  } catch {
    return [...DEFAULT_SIZE_PRESETS];
  }
}

/** Writes presets to localStorage. Storage errors are ignored; the in-memory list still works. */
export function saveSizePresets(presets: readonly number[]): void {
  try {
    localStorage.setItem(STORAGE_KEY_SIZE_PRESETS, JSON.stringify(presets));
  } catch {
    // Storage unavailable: presets last for this session only.
  }
}
