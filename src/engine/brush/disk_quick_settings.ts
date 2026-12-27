// Sends quick-setting edits of disk presets to Rust (`rust_studio_set`) one at a time, newest value per field.
// A slider drag can produce many edits; only the latest unsent value of each field is kept, so calls never pile up.
import { studioClient, type StudioQuickChange, type StudioSnapshot } from "@/engine/brush/studio_client";

export type QuickField = StudioQuickChange["field"];

export interface QuickSettingQueue {
  /** Queues `change` for `presetId`. Replaces an unsent value of the same field. */
  enqueue: (presetId: string, change: StudioQuickChange) => void;
  /** True while a value of `field` for `presetId` is queued and not yet sent. */
  hasUnsent: (presetId: string, field: QuickField) => boolean;
  /** Resolves when nothing is queued or in flight. */
  settled: () => Promise<void>;
}

type SendFn = (presetId: string, change: StudioQuickChange) => Promise<unknown>;

/** Builds a queue that sends one change at a time through `send`. Failures are logged and the queue moves on. */
export function createQuickSettingQueue(send: SendFn): QuickSettingQueue {
  const unsent = new Map<string, { presetId: string; change: StudioQuickChange }>();
  let drain: Promise<void> | null = null;

  const keyOf = (presetId: string, field: QuickField) => `${presetId}\u0000${field}`;

  async function runDrain(): Promise<void> {
    while (unsent.size > 0) {
      const [key, next] = unsent.entries().next().value as [string, { presetId: string; change: StudioQuickChange }];
      unsent.delete(key);
      try {
        await send(next.presetId, next.change);
      } catch (error) {
        console.warn("Failed to set brush quick setting in Rust:", error);
      }
    }
  }

  function startDrain(): void {
    if (drain !== null) return;
    drain = runDrain().finally(() => {
      drain = null;
    });
  }

  return {
    enqueue(presetId, change) {
      unsent.set(keyOf(presetId, change.field), { presetId, change });
      startDrain();
    },
    hasUnsent(presetId, field) {
      return unsent.has(keyOf(presetId, field));
    },
    async settled() {
      while (drain !== null) await drain;
    },
  };
}

/** The queue the app uses for disk presets. */
export const diskQuickSettings = createQuickSettingQueue((presetId, change) =>
  studioClient.setQuick(presetId, change)
);

/** Values of a snapshot that the UI should show now, per field. Fields with no unsaved value are omitted. */
export interface QuickValues {
  size?: number;
  opacity?: number;
  flow?: number;
  spacing?: { value: number; auto: boolean };
}

/**
 * Picks the snapshot's unsaved values for the window's active preset, or `null` when the snapshot is for another
 * preset or older than the last one applied. Fields with a newer unsent local value are left out, so a late
 * echo of an older edit does not make the slider jump back during a drag.
 */
export function quickValuesToApply(
  snapshot: StudioSnapshot,
  activePresetId: string,
  lastRevision: number,
  hasUnsent: (field: QuickField) => boolean
): QuickValues | null {
  if (snapshot.presetId !== activePresetId || snapshot.revision <= lastRevision) return null;
  const values: QuickValues = {};
  const { unsaved } = snapshot;
  if (unsaved.size !== null && !hasUnsent("size")) values.size = unsaved.size;
  if (unsaved.opacity !== null && !hasUnsent("opacity")) values.opacity = unsaved.opacity;
  if (unsaved.flow !== null && !hasUnsent("flow")) values.flow = unsaved.flow;
  if (unsaved.spacing !== null && !hasUnsent("spacing")) values.spacing = unsaved.spacing;
  return values;
}
