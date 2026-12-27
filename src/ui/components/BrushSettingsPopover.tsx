import { useState, useCallback, useEffect, useRef, type FC, type KeyboardEvent, type MutableRefObject } from "react";
import { useStore } from "zustand";
import {
  SlidersHorizontal,
  Check,
  ExternalLink,
  RotateCcw,
  CopyPlus,
  Save,
  X,
} from "lucide-react";
import { brushPresetStore, saveBrush, saveNewBrush } from "@/ui/stores/saved_brushes";
import { selectIsModified } from "@/ui/stores/brush_preset_store";
import type { BrushPreset, StrokeSmoothingConfig } from "@/types/brush";
import type { CurvePoint } from "@/engine/math/dynamics_curve";
import { useBrushStudioDraft, type StudioExternalLevels } from "@/ui/hooks/useBrushStudioDraft";
import { BrushStudioCategories } from "@/ui/components/brush_studio/BrushStudioCategories";
import { BrushStudioInspector } from "@/ui/components/brush_studio/BrushStudioInspector";
import { BrushStudioDrawingPad } from "@/ui/components/brush_studio/BrushStudioDrawingPad";
import { useWindowKeyShortcuts } from "@/ui/hooks/useWindowKeyShortcuts";
import { isDiskPresetId } from "@/engine/drawing_app_engine";
import { captureDiskDynamicsBaseline, restoreDiskDynamicsBaseline } from "@/engine/brush/disk_dynamics";
import { useBrushStore } from "@/ui/stores/brush_store";
import { useDiskDynamicsSnapshot } from "@/ui/hooks/useDiskDynamicsSnapshot";

export interface BrushStudioContentProps {
  sourcePreset?: BrushPreset | null;
  onClose?: () => void;
  onDetach?: () => void;
  isDetached?: boolean;
  /** Called with every draft change so it reaches the live brush, e.g. to hand it to the main window. Defaults to applying locally. */
  onApply?: (preset: BrushPreset, smoothing: StrokeSmoothingConfig, pressureCurve: CurvePoint[]) => void;
  /** Size and opacity the main window changed while this studio is open. */
  externalLevels?: StudioExternalLevels | null;
  /** Receives the Cancel action (restore the opening brush, then close), so window chrome can trigger it. */
  cancelRef?: MutableRefObject<(() => void) | null>;
  /** Writes the brush to its .kpp file. Defaults to saving the main window's active brush. Resolves true when written. */
  onSave?: () => Promise<boolean>;
  /** Creates a new .kpp file with this name. Defaults to creating it from the main window's active brush. */
  onSaveNew?: (name: string) => void;
}

/**
 * Scroll box for the middle inspector. It must stay a block container (no `flex`): as a flex column,
 * its pages shrink to fit the column and clip their bottoms instead of overflowing and scrolling.
 */
export const INSPECTOR_SCROLL_CLASS =
  "studio-scrollbar w-96 min-h-0 shrink-0 border-r border-zinc-200 dark:border-white/5 overflow-y-scroll overflow-x-hidden bg-white dark:bg-zinc-900/90";

const TOOLBAR_BUTTON_CLASS =
  "flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium border border-zinc-200 dark:border-zinc-700 bg-white dark:bg-zinc-800 text-zinc-700 dark:text-zinc-300 hover:bg-zinc-50 dark:hover:bg-zinc-700 disabled:opacity-35 disabled:cursor-not-allowed cursor-pointer transition-all";

interface SaveNewBrushFormProps {
  defaultName: string;
  onSubmit: (name: string) => void;
  onCancel: () => void;
}

/** Inline name field for "Save New": window.prompt is not available in the Tauri webview. */
const SaveNewBrushForm: FC<SaveNewBrushFormProps> = ({ defaultName, onSubmit, onCancel }) => {
  const [name, setName] = useState(defaultName);
  const trimmedName = name.trim();
  const submit = () => {
    if (trimmedName) onSubmit(trimmedName);
  };
  const handleKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") submit();
    if (e.key === "Escape") onCancel();
  };

  return (
    <div className="flex items-center gap-1.5 min-w-0">
      <input
        autoFocus
        type="text"
        aria-label="New brush name"
        value={name}
        onChange={(e) => setName(e.target.value)}
        onKeyDown={handleKeyDown}
        placeholder="Brush preset name"
        className="w-40 max-w-full px-2.5 py-1.5 text-xs rounded-lg border border-zinc-200 dark:border-zinc-700 bg-white dark:bg-zinc-800 text-zinc-900 dark:text-zinc-100 focus:outline-none focus:ring-1 focus:ring-blue-500"
      />
      <button
        type="button"
        onClick={submit}
        disabled={!trimmedName}
        title="Create new brush"
        aria-label="Create new brush"
        className="p-1.5 rounded-lg text-emerald-600 hover:bg-zinc-200 dark:text-emerald-400 dark:hover:bg-zinc-700 disabled:opacity-35 disabled:cursor-not-allowed cursor-pointer transition-colors"
      >
        <Check className="w-3.5 h-3.5" />
      </button>
      <button
        type="button"
        onClick={onCancel}
        title="Cancel new brush"
        aria-label="Cancel new brush"
        className="p-1.5 rounded-lg text-zinc-500 hover:bg-zinc-200 dark:text-zinc-400 dark:hover:bg-zinc-700 cursor-pointer transition-colors"
      >
        <X className="w-3.5 h-3.5" />
      </button>
    </div>
  );
};

/**
 * 3-Column Procreate-style Brush Studio content.
 * Can be rendered inside a full-window modal or a standalone detached window.
 */
export const BrushStudioContent: FC<BrushStudioContentProps> = ({
  sourcePreset,
  onClose,
  onDetach,
  isDetached = false,
  onApply,
  externalLevels,
  cancelRef,
  onSave,
  onSaveNew,
}) => {
  const {
    draftPreset,
    draftSmoothing,
    draftPressureCurve,
    isDirty,
    selectedCategory,
    setSelectedCategory,
    updateDraftEngineParams,
    updateDraftSmoothing,
    updateDraftPressureCurve,
    updateDraftMetadata,
    revertToInitial,
    markSaved,
  } = useBrushStudioDraft(sourcePreset, { applyDraft: onApply, externalLevels });

  // The attached studio checks the file's dirty state; a detached one only knows its own draft.
  const storeModified = useStore(brushPresetStore, (s) => selectIsModified(s, draftPreset.presetId));
  // A disk preset's dynamics are unsaved in Rust, not in the TS draft, so Rust's dirty flag counts too.
  const diskPresetId = isDiskPresetId(draftPreset.presetId) ? draftPreset.presetId : null;
  const diskDirty = useDiskDynamicsSnapshot(diskPresetId)?.dirty ?? false;
  const canSaveFile = (isDetached ? isDirty : storeModified) || diskDirty;
  const [newBrushName, setNewBrushName] = useState<string | null>(null);

  // Changes are already live, so Done only closes.
  const handleDone = useCallback(() => {
    onClose?.();
  }, [onClose]);

  // A disk preset's dynamics live in Rust: they are baselined when the studio opens and after each save.
  useEffect(() => {
    if (diskPresetId === null) return;
    captureDiskDynamicsBaseline(diskPresetId).catch((error: unknown) => console.warn("Failed to read brush dynamics:", error));
  }, [diskPresetId]);

  /** Sends the opening dynamics back to Rust (disk presets only). Resolves when Rust holds them. */
  const revertDiskDynamics = useCallback(async () => {
    if (diskPresetId === null) return;
    await restoreDiskDynamicsBaseline(diskPresetId).catch((error: unknown) => console.warn("Failed to restore brush dynamics:", error));
    useBrushStore.getState().bumpBrushSettingsRevision();
  }, [diskPresetId]);

  const handleSave = useCallback(async () => {
    const written = await (onSave ?? saveBrush)();
    if (!written) return;
    markSaved();
    if (diskPresetId !== null) {
      await captureDiskDynamicsBaseline(diskPresetId).catch((error: unknown) => console.warn("Failed to read brush dynamics:", error));
    }
  }, [onSave, markSaved, diskPresetId]);

  const handleReset = useCallback(() => {
    revertToInitial();
    void revertDiskDynamics();
  }, [revertToInitial, revertDiskDynamics]);

  // Cancel, Cmd+W and the window's close button put the opening brush back before closing.
  // A disk preset closes once Rust holds the opening dynamics, so the restore is not cut off.
  const handleCancel = useCallback(() => {
    revertToInitial();
    if (diskPresetId === null) {
      onClose?.();
      return;
    }
    void revertDiskDynamics().finally(() => onClose?.());
  }, [revertToInitial, revertDiskDynamics, diskPresetId, onClose]);

  useEffect(() => {
    if (!cancelRef) return;
    cancelRef.current = handleCancel;
    return () => {
      cancelRef.current = null;
    };
  }, [cancelRef, handleCancel]);

  const handleSaveNewSubmit = useCallback(
    (name: string) => {
      setNewBrushName(null);
      (onSaveNew ?? saveNewBrush)(name);
      onClose?.();
    },
    [onSaveNew, onClose]
  );

  return (
    <div className="flex flex-col h-full w-full select-none overflow-hidden bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100">
      {/* Action Toolbar (when detached or header actions) */}
      <div className="flex items-center justify-between px-5 py-3 border-b border-zinc-200 dark:border-white/5 bg-zinc-50/80 dark:bg-zinc-800/50 shrink-0">
        <div className="flex items-center gap-3 min-w-0">
          <div className="p-1.5 rounded-lg bg-blue-600 text-white shrink-0">
            <SlidersHorizontal className="w-4 h-4" />
          </div>
          <div className="flex items-center gap-2 min-w-0">
            <span className="text-sm font-bold text-zinc-900 dark:text-zinc-100 truncate">
              {draftPreset.displayName}
            </span>
            {isDirty && (
              <span className="text-[10px] font-mono px-2 py-0.5 rounded-full bg-amber-500/15 text-amber-600 dark:text-amber-400 font-semibold shrink-0">
                * Modified
              </span>
            )}
          </div>
        </div>

        {/* Toolbar Buttons */}
        <div className="flex items-center gap-2">
          {onDetach && !isDetached && (
            <button
              type="button"
              onClick={onDetach}
              title="Detach into standalone window"
              aria-label="Detach Brush Studio into standalone window"
              className="p-1.5 rounded-lg text-zinc-500 hover:text-zinc-900 hover:bg-zinc-200 dark:text-zinc-400 dark:hover:text-zinc-100 dark:hover:bg-zinc-800 transition-colors cursor-pointer"
            >
              <ExternalLink className="w-4 h-4" />
            </button>
          )}

          <button
            type="button"
            onClick={handleReset}
            disabled={!isDirty && !diskDirty}
            title="Reset tweaks to baseline"
            aria-label="Reset tweaks to baseline"
            className={TOOLBAR_BUTTON_CLASS}
          >
            <RotateCcw className="w-3.5 h-3.5" />
            <span className="hidden sm:inline">Reset</span>
          </button>

          <button
            type="button"
            onClick={() => void handleSave()}
            disabled={!canSaveFile}
            title="Save this brush to its file"
            aria-label="Save this brush to its file"
            className={TOOLBAR_BUTTON_CLASS}
          >
            <Save className="w-3.5 h-3.5" />
            <span className="hidden sm:inline">Save</span>
          </button>

          {newBrushName === null ? (
            <button
              type="button"
              onClick={() => setNewBrushName(`${draftPreset.displayName} Copy`)}
              title="Save as a new brush file"
              aria-label="Save as a new brush file"
              className={TOOLBAR_BUTTON_CLASS}
            >
              <CopyPlus className="w-3.5 h-3.5" />
              <span className="hidden sm:inline">Save New...</span>
            </button>
          ) : (
            <SaveNewBrushForm
              defaultName={newBrushName}
              onSubmit={handleSaveNewSubmit}
              onCancel={() => setNewBrushName(null)}
            />
          )}

          {onClose && (
            <button
              type="button"
              onClick={handleCancel}
              title="Discard tweaks and close"
              aria-label="Cancel and close Brush Studio"
              className="px-3.5 py-1.5 rounded-lg text-xs font-medium text-zinc-600 hover:text-zinc-900 hover:bg-zinc-200 dark:text-zinc-400 dark:hover:text-zinc-100 dark:hover:bg-zinc-800 transition-colors cursor-pointer"
            >
              Cancel
            </button>
          )}

          <button
            type="button"
            onClick={handleDone}
            title="Save changes to active preset"
            aria-label="Save changes to active preset"
            className="flex items-center gap-1.5 px-4 py-1.5 rounded-lg text-xs font-semibold shadow-xs transition-all cursor-pointer bg-blue-600 hover:bg-blue-500 active:scale-98 text-white shadow-blue-500/25"
          >
            <Check className="w-3.5 h-3.5" />
            <span>Done</span>
          </button>
        </div>
      </div>

      {/* Main 3-Column Layout */}
      <div className="flex-1 flex overflow-hidden">
        {/* Left Navigation Rail (Categories) */}
        <BrushStudioCategories
          selectedCategory={selectedCategory}
          onSelectCategory={setSelectedCategory}
          isDirty={isDirty}
          hiddenIds={diskPresetId !== null ? ["stroke_path"] : []}
        />

        {/* Middle Settings Inspector */}
        <div className={INSPECTOR_SCROLL_CLASS}>
          <BrushStudioInspector
            category={selectedCategory}
            draftPreset={draftPreset}
            draftSmoothing={draftSmoothing}
            draftPressureCurve={draftPressureCurve}
            onUpdateEngineParams={updateDraftEngineParams}
            onUpdateSmoothing={updateDraftSmoothing}
            onUpdatePressureCurve={updateDraftPressureCurve}
            onUpdateMetadata={updateDraftMetadata}
            onRevertToInitial={revertToInitial}
          />
        </div>

        {/* Right Interactive Drawing Pad */}
        <div className="flex-1 h-full min-w-0 flex overflow-hidden">
          <BrushStudioDrawingPad
            draftPreset={draftPreset}
            draftSmoothing={draftSmoothing}
            draftPressureCurve={draftPressureCurve}
          />
        </div>
      </div>
    </div>
  );
};

export interface BrushSettingsPopoverProps {
  isOpen: boolean;
  onClose: () => void;
  activeColor?: string;
  onDetach?: () => void;
}

/**
 * Full-window Brush Studio modal dialog.
 * Opens with window frame and backdrop blur, with option to detach into standalone window.
 */
export const BrushSettingsPopover: FC<BrushSettingsPopoverProps> = ({
  isOpen,
  onClose,
  onDetach,
}) => {
  // Cmd+W cancels: the studio restores the opening brush before it closes.
  const cancelRef = useRef<(() => void) | null>(null);
  useWindowKeyShortcuts({
    onClose: () => (cancelRef.current ? cancelRef.current() : onClose()),
  });

  if (!isOpen) return null;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Brush Studio"
      data-native-ui="brush-studio"
      onPointerDown={(e) => e.stopPropagation()}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 dark:bg-black/80 backdrop-blur-md p-3 sm:p-6 animate-in fade-in duration-150 select-none"
    >
      <div className="w-full max-w-7xl h-full max-h-[92vh] bg-white dark:bg-zinc-900 border border-zinc-200 dark:border-zinc-800 rounded-2xl shadow-2xl overflow-hidden flex flex-col animate-in zoom-in-95 duration-150">
        <BrushStudioContent
          cancelRef={cancelRef}
          onClose={onClose}
          onDetach={onDetach}
          isDetached={false}
        />
      </div>
    </div>
  );
};
