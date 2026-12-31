import { useEffect, useMemo, useState } from "react";
import { optionsFromSnapshot, type DiskOptionState } from "@/engine/brush/disk_dynamics";
import { diskQuickSettings } from "@/engine/brush/disk_quick_settings";
import { studioClient, type StudioSnapshot } from "@/engine/brush/studio_client";
import { useBrushStore } from "@/ui/stores/brush_store";

/**
 * The latest Rust snapshot of a disk preset, or `null` when there is none yet. Re-reads whenever the brush settings
 * revision moves (Cancel, Reset and Save bump it). While the queue is busy, `brush-changed` events are not applied:
 * an echo of an older edit must not move a slider back during a drag. A re-read runs once the queue settles instead,
 * so the last edit (and `dirty`) is never missed.
 */
export function useDiskDynamicsSnapshot(presetId: string | null): StudioSnapshot | null {
  const settingsRevision = useBrushStore((state) => state.brushSettingsRevision);
  const [snapshot, setSnapshot] = useState<StudioSnapshot | null>(null);

  useEffect(() => {
    if (presetId === null) return;
    let active = true;
    let rereadQueued = false;
    const apply = (next: StudioSnapshot) => {
      if (active) setSnapshot(next);
    };
    const warn = (error: unknown) => console.warn("Failed to read brush dynamics from Rust:", error);
    void diskQuickSettings
      .settled()
      .then(() => studioClient.open(presetId))
      .then(apply, warn);

    // One re-read at a time: many events during a drag collapse into one read after the queue settles.
    const rereadWhenIdle = () => {
      if (rereadQueued) return;
      rereadQueued = true;
      void diskQuickSettings
        .settled()
        .then(() => {
          rereadQueued = false;
          return studioClient.open(presetId);
        })
        .then((next) => {
          // A newer edit is queued again: its own re-read follows, so this older read is dropped.
          if (!diskQuickSettings.isBusy()) apply(next);
        }, warn);
    };
    const unlistenPromise = studioClient.onBrushChanged((next) => {
      if (next.presetId !== presetId) return;
      if (diskQuickSettings.isBusy()) rereadWhenIdle();
      else apply(next);
    });
    return () => {
      active = false;
      void unlistenPromise.then((unlisten) => unlisten());
    };
  }, [presetId, settingsRevision]);

  return snapshot;
}

/** The panel's Krita options for a disk preset, or `null` when there is no disk preset or no snapshot yet. */
export function useDiskOptions(presetId: string | null): DiskOptionState[] | null {
  const snapshot = useDiskDynamicsSnapshot(presetId);
  return useMemo(() => {
    if (presetId === null || snapshot === null || snapshot.presetId !== presetId) return null;
    return optionsFromSnapshot(snapshot);
  }, [presetId, snapshot]);
}
