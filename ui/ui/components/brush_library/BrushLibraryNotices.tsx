/**
 * Notes after a pick, an import or a library change: why a brush is coming soon, or why something failed.
 * Renders nothing when there is no note. Keeps the native UI rects in sync when a note appears or goes.
 */

import { useEffect, type FC } from "react";
import { useStore } from "zustand";
import { X } from "lucide-react";
import { brushNoticeStore } from "@/ui/stores/brush_import";
import { brushLibraryStore } from "@/ui/stores/brush_library";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";

export const BrushLibraryNotices: FC = () => {
  const importError = useStore(brushNoticeStore, (s) => s.importError);
  const loadNotice = useStore(brushNoticeStore, (s) => s.loadNotice);
  const libraryError = useStore(brushLibraryStore, (s) => s.error);
  const hasComingSoon = loadNotice !== null && !loadNotice.engineSupported;
  const hasNotice = importError !== null || hasComingSoon || libraryError !== null;

  useEffect(() => {
    triggerNativeUiRectsSync();
  }, [hasNotice]);

  const dismissNotice = () => {
    brushNoticeStore.getState().setImportError(null);
    brushNoticeStore.getState().setLoadNotice(null);
    brushLibraryStore.getState().setError(null);
  };

  if (!hasNotice) return null;

  return (
    <div
      data-native-ui="brush-notice"
      role="status"
      onPointerDown={(e) => e.stopPropagation()}
      className="mx-3 mb-3 max-w-full overflow-hidden rounded-lg border border-zinc-200 dark:border-white/10 bg-white dark:bg-zinc-800/80 p-2 text-[11px] text-zinc-700 dark:text-zinc-200 shadow-xs shrink-0"
    >
      <div className="flex items-start gap-2 min-w-0">
        <div className="flex flex-col gap-1 min-w-0 flex-1 max-h-40 overflow-y-auto">
          {hasComingSoon && (
            <p className="font-semibold text-amber-700 dark:text-amber-300">
              Coming soon: this brush&apos;s engine is not available yet. Painting stays off until you pick another brush or the eraser.
            </p>
          )}
          {importError !== null && <p className="font-medium text-red-700 dark:text-red-300 break-words min-w-0">{importError}</p>}
          {libraryError !== null && <p className="font-medium text-red-700 dark:text-red-300 break-words min-w-0">{libraryError}</p>}
        </div>
        <button
          type="button"
          onClick={dismissNotice}
          title="Dismiss"
          aria-label="Dismiss brush notes"
          className="p-1 rounded-md text-zinc-400 hover:text-zinc-700 hover:bg-zinc-100 dark:hover:text-zinc-200 dark:hover:bg-zinc-700/60 cursor-pointer shrink-0"
        >
          <X className="w-3.5 h-3.5" />
        </button>
      </div>
    </div>
  );
};
