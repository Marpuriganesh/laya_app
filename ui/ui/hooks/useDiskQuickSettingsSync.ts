import { useEffect } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { diskQuickSettings, quickValuesToApply, type QuickValues } from "@/engine/brush/disk_quick_settings";
import { studioClient } from "@/engine/brush/studio_client";
import { useBrushStore } from "@/ui/stores/brush_store";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";

/**
 * Shows the size, opacity, flow and spacing Rust holds for the active disk preset, from `brush-changed`.
 * Only the display and the TS copy of the engine change here; nothing is sent back to Rust.
 */
function showQuickValues(values: QuickValues, dirty: boolean): void {
  globalDrawingEngine.applyNativeQuickValues(values);
  if (values.size !== undefined) {
    const size = values.size;
    useBrushStore.setState((state) => ({ brushSize: size, brushSettingsRevision: state.brushSettingsRevision + 1 }));
    useDocumentStore.setState((state) => ({ brushSize: size, brushSettingsRevision: state.brushSettingsRevision + 1 }));
  }
  if (values.opacity !== undefined) {
    const opacity = values.opacity;
    useBrushStore.setState((state) => ({ brushOpacity: opacity, brushSettingsRevision: state.brushSettingsRevision + 1 }));
    useDocumentStore.setState((state) => ({ brushOpacity: opacity, brushSettingsRevision: state.brushSettingsRevision + 1 }));
  }
  useBrushStore.setState((state) => ({
    isCurrentBrushDirty: dirty || Boolean(state.dirtyPresets[state.activePresetId]),
  }));
}

/** Keeps this window's brush values in step with Rust. Mount once per window. */
export function useDiskQuickSettingsSync(): void {
  useEffect(() => {
    let lastRevision = 0;
    let disposed = false;
    let unlisten: UnlistenFn | null = null;

    studioClient
      .onBrushChanged((snapshot) => {
        const activeId = globalDrawingEngine.getActiveBrush?.()?.presetId;
        if (!activeId) return;
        const values = quickValuesToApply(snapshot, activeId, lastRevision, (field) =>
          diskQuickSettings.hasUnsent(activeId, field)
        );
        if (values === null) return;
        lastRevision = snapshot.revision;
        showQuickValues(values, snapshot.dirty);
      })
      .then(
        (stop) => {
          if (disposed) stop();
          else unlisten = stop;
        },
        (error: unknown) => console.warn("brush-changed listener unavailable:", error)
      );

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
}
