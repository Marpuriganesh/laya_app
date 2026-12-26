/**
 * Brush Preset Repository
 * Storage boundary for brush presets. The store talks to this interface only;
 * the Tauri implementation maps to the `rust_preset_*` commands in
 * src-tauri/src/preset_commands.rs.
 */

import {
  DEFAULT_STROKE_SMOOTHING_CONFIG,
  type BrushPreset,
  type StrokeSmoothingConfig,
} from "@/types/brush";

export interface PresetListResult {
  readonly presets: BrushPreset[];
  /** Per-preset warning messages keyed by preset id. */
  readonly warnings: Record<string, string>;
}

export interface PresetRepository {
  list(): Promise<PresetListResult>;
  overwrite(preset: BrushPreset): Promise<void>;
  /** Saves `preset` as a new file derived from `sourceId`. Resolves to the new id. */
  saveNew(sourceId: string, preset: BrushPreset): Promise<string>;
  delete(id: string): Promise<void>;
}

export type InvokeFn = (command: string, args?: Record<string, unknown>) => Promise<unknown>;

/** Wire shape of `PresetDto` (camelCase, see src-tauri/src/preset_dto.rs). */
interface PresetWire {
  presetId: string;
  displayName: string;
  engineType: string;
  thumbnailPngData: number[];
  tags: string[];
  smoothingConfig: StrokeSmoothingConfig | null;
  warning: string | null;
  /** Read-only: the backend sets it on list and ignores it on writes. */
  engineSupported?: boolean;
  engineParameters: BrushPreset["engineParameters"];
}

interface PresetListWire {
  presets: PresetWire[];
  warnings: { id: string; message: string }[];
}

/** Structural equality for JSON-like values (plain objects, arrays, primitives, typed arrays). */
export function deepEqual(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true;
  if (typeof left !== "object" || typeof right !== "object" || left === null || right === null) {
    return false;
  }
  if (Array.isArray(left) !== Array.isArray(right)) return false;
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  if (leftKeys.length !== rightKeys.length) return false;
  return leftKeys.every((key) =>
    deepEqual((left as Record<string, unknown>)[key], (right as Record<string, unknown>)[key]),
  );
}

function toBrushPreset(wire: PresetWire, nullSmoothingIds: Set<string>): BrushPreset {
  if (wire.smoothingConfig === null) {
    nullSmoothingIds.add(wire.presetId);
  }
  return {
    presetId: wire.presetId,
    displayName: wire.displayName,
    engineType: wire.engineType as BrushPreset["engineType"],
    thumbnailPngData: new Uint8Array(wire.thumbnailPngData),
    engineParameters: wire.engineParameters,
    smoothingConfig: wire.smoothingConfig ?? DEFAULT_STROKE_SMOOTHING_CONFIG,
    tags: wire.tags,
    engineSupported: wire.engineSupported,
  };
}

export function createTauriPresetRepository(invoke: InvokeFn): PresetRepository {
  // Ids whose file had no smoothing config. Their default is written back as null.
  const nullSmoothingIds = new Set<string>();

  /** Null is sent only for files that had null and still hold the default. */
  const smoothingForWire = (sourceId: string, smoothingConfig: StrokeSmoothingConfig) =>
    nullSmoothingIds.has(sourceId) && deepEqual(smoothingConfig, DEFAULT_STROKE_SMOOTHING_CONFIG)
      ? null
      : smoothingConfig;

  /** Thumbnail bytes are read-only: the backend ignores them, so an empty list is sent. */
  const toWire = (preset: BrushPreset, smoothingSourceId: string): PresetWire => ({
    presetId: preset.presetId,
    displayName: preset.displayName,
    engineType: preset.engineType,
    thumbnailPngData: [],
    tags: [...preset.tags],
    smoothingConfig: smoothingForWire(smoothingSourceId, preset.smoothingConfig),
    warning: null,
    engineParameters: preset.engineParameters,
  });

  return {
    async list() {
      const wire = (await invoke("rust_preset_list")) as PresetListWire;
      nullSmoothingIds.clear();
      const presets = wire.presets.map((preset) => toBrushPreset(preset, nullSmoothingIds));
      const warnings: Record<string, string> = {};
      for (const preset of wire.presets) {
        if (preset.warning !== null) warnings[preset.presetId] = preset.warning;
      }
      for (const entry of wire.warnings) {
        warnings[entry.id] = entry.message;
      }
      return { presets, warnings };
    },

    async overwrite(preset) {
      await invoke("rust_preset_overwrite", { preset: toWire(preset, preset.presetId) });
    },

    async saveNew(sourceId, preset) {
      return (await invoke("rust_preset_save_new", {
        sourceId,
        preset: toWire(preset, sourceId),
      })) as string;
    },

    async delete(id) {
      await invoke("rust_preset_delete", { id });
    },
  };
}
