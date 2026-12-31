/**
 * Brush Library Content
 * Shows the brushes in folders, Photoshop-style: Favourites (when any are starred), Basic (shipped),
 * My Brushes (saved by the user), then one folder per imported bundle or single preset file.
 * Each row has a brush tip, name, a stroke preview painted by the Rust engine, a favourite star and a
 * settings button that opens the Brush Studio for that brush. Also imports Krita bundles and presets.
 */

import { useState, useRef, useEffect, useMemo, type FC, type ChangeEvent, type KeyboardEvent } from "react";
import {
  Brush,
  ChevronDown,
  ChevronRight,
  Folder,
  FolderOpen,
  RotateCcw,
  Search,
  Settings2,
  Star,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { useStore } from "zustand";
import { brushPresetStore, importBrushFiles, refreshBrushLibrary, revertBrush } from "@/ui/stores/saved_brushes";
import { brushNoticeStore } from "@/ui/stores/brush_import";
import { brushLibraryStore, loadBrushLibrary, type LibraryFolderWire } from "@/ui/stores/brush_library";
import { groupLibraryPresets, isGroupOpen, normaliseQuery, type LibraryGroup } from "@/ui/stores/brush_library_groups";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { BrushLibraryPreview } from "@/ui/components/BrushLibraryPreview";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";
import { useTheme } from "@/ui/theme/ThemeProvider";
import type { BrushPreset, BrushTip, GeneratedBrushTip } from "@/types/brush";

export interface BrushLibraryContentProps {
  onOpenSettings?: (preset: BrushPreset) => void;
}

/** Stroke preview size in CSS pixels. Rows are sized so the preview fits beside the name. */
const PREVIEW_CSS_WIDTH = 176;
const PREVIEW_CSS_HEIGHT = 40;

/** Tip thumbnail square size in CSS pixels. */
const TIP_THUMB_SIZE = 28;
/** Row thumbnail square size in CSS pixels: the brush's own PNG, or the tip drawing when it has none. */
const THUMB_SIZE = 36;
/** Padding inside the thumbnail square so the tip never touches the edge. */
const TIP_THUMB_PADDING = 2;
/**
 * Minimum aspect ratio used for drawing. Very flat chisel tips (aspect near 0)
 * would become invisible hairlines, so the preview clamps them to stay visible.
 */
const MIN_PREVIEW_ASPECT = 0.2;

/** Fallback tip for presets without a pixelbrush tip: a plain solid dot. */
const FALLBACK_TIP: GeneratedBrushTip = {
  tipType: "generated",
  diameter: 1,
  hardness: 1,
  aspectRatio: 1,
  angleRadians: 0,
};

/** Returns the brush tip to show for a preset (its real tip, or a plain dot). */
const resolvePresetTip = (preset: BrushPreset): BrushTip => {
  const params = preset.engineParameters;
  if (params && params.engineId === "pixelbrush" && params.brushTip) {
    return params.brushTip;
  }
  return FALLBACK_TIP;
};

/** Ink colour for the tip: light on dark themes, dark on light themes. */
const tipInkRgb = (isDark: boolean): number => (isDark ? 240 : 30);

/**
 * Draws a predefined raster tip mask (8-bit alpha, or RGBA) scaled to fit the square.
 * The mask is copied into an offscreen canvas first so drawImage can scale it.
 */
const drawPredefinedTip = (
  ctx: CanvasRenderingContext2D,
  tip: Extract<BrushTip, { tipType: "predefined" }>,
  drawSize: number,
  rgb: number,
): void => {
  const tipW = tip.width;
  const tipH = tip.height;
  if (tipW <= 0 || tipH <= 0 || !tip.imageData) return;

  const offscreen = document.createElement("canvas");
  offscreen.width = tipW;
  offscreen.height = tipH;
  const octx = offscreen.getContext("2d");
  if (!octx) return;

  const imgData = octx.createImageData(tipW, tipH);
  const pixelCount = tipW * tipH;
  const isRgba = tip.imageData.length === pixelCount * 4;
  for (let i = 0; i < pixelCount; i++) {
    const alpha = isRgba ? tip.imageData[i * 4 + 3] : tip.imageData[i];
    imgData.data[i * 4 + 0] = rgb;
    imgData.data[i * 4 + 1] = rgb;
    imgData.data[i * 4 + 2] = rgb;
    imgData.data[i * 4 + 3] = alpha;
  }
  octx.putImageData(imgData, 0, 0);

  // Uniform scale so the mask fits the square without distortion.
  const scale = Math.min(drawSize / tipW, drawSize / tipH);
  const drawW = tipW * scale;
  const drawH = tipH * scale;
  const offsetX = (TIP_THUMB_SIZE - drawW) * 0.5;
  const offsetY = (TIP_THUMB_SIZE - drawH) * 0.5;
  ctx.drawImage(offscreen, offsetX, offsetY, drawW, drawH);
};

/**
 * Draws one analytical dab (generated tip) centred in the square.
 * Hardness is the fraction of the radius that stays fully opaque; beyond it
 * alpha falls linearly to zero at the edge. Aspect ratio squashes the dab
 * along its minor axis, and the angle rotates it, matching the tip definition.
 */
const drawGeneratedTip = (
  ctx: CanvasRenderingContext2D,
  tip: GeneratedBrushTip,
  drawSize: number,
  rgb: number,
): void => {
  const center = TIP_THUMB_SIZE / 2;
  const radius = drawSize / 2;
  const hardness = Math.min(1, Math.max(0, tip.hardness));
  const aspect = Math.min(1, Math.max(MIN_PREVIEW_ASPECT, tip.aspectRatio));

  ctx.save();
  ctx.translate(center, center);
  ctx.rotate(tip.angleRadians);
  ctx.scale(1, aspect);

  const gradient = ctx.createRadialGradient(0, 0, 0, 0, 0, radius);
  const ink = `rgb(${rgb}, ${rgb}, ${rgb})`;
  const inkTransparent = `rgba(${rgb}, ${rgb}, ${rgb}, 0)`;
  gradient.addColorStop(0, ink);
  gradient.addColorStop(hardness, ink);
  gradient.addColorStop(1, inkTransparent);
  ctx.fillStyle = gradient;
  ctx.fillRect(-radius, -radius, radius * 2, radius * 2);
  ctx.restore();
};

/**
 * Brush tip thumbnail. Shows the brush tip itself (not a stored stroke image),
 * scaled to fit a fixed square so every tip is clearly visible.
 */
const BrushTipThumbnail: FC<{ tip: BrushTip }> = ({ tip }) => {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const { resolvedTheme } = useTheme();

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    // Backing store at device pixel ratio so the tip stays crisp on retina.
    const dpr = window.devicePixelRatio || 1;
    canvas.width = TIP_THUMB_SIZE * dpr;
    canvas.height = TIP_THUMB_SIZE * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, TIP_THUMB_SIZE, TIP_THUMB_SIZE);

    const drawSize = TIP_THUMB_SIZE - TIP_THUMB_PADDING * 2;
    const rgb = tipInkRgb(resolvedTheme === "dark");
    if (tip.tipType === "predefined") {
      drawPredefinedTip(ctx, tip, drawSize, rgb);
    } else {
      drawGeneratedTip(ctx, tip, drawSize, rgb);
    }
  }, [tip, resolvedTheme]);

  return (
    <canvas
      ref={canvasRef}
      style={{ width: TIP_THUMB_SIZE, height: TIP_THUMB_SIZE }}
      className="block shrink-0"
      aria-hidden="true"
    />
  );
};

/** First bytes of every PNG file. A `.kpp` thumbnail without them is not a picture. */
const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47];

const isPngBytes = (bytes: Uint8Array | null | undefined): bytes is Uint8Array =>
  bytes !== null && bytes !== undefined && bytes.length > PNG_SIGNATURE.length && PNG_SIGNATURE.every((byte, i) => bytes[i] === byte);

/**
 * The brush's own image, the PNG stored inside its `.kpp`. Falls back to the tip drawing when the file has no
 * PNG or the image fails to decode.
 */
const PresetThumbnail: FC<{ preset: BrushPreset }> = ({ preset }) => {
  const bytes = preset.thumbnailPngData;
  const [failed, setFailed] = useState(false);
  const imageUrl = useMemo(
    () => (isPngBytes(bytes) ? URL.createObjectURL(new Blob([bytes as BlobPart], { type: "image/png" })) : null),
    [bytes],
  );

  useEffect(() => () => {
    if (imageUrl !== null) URL.revokeObjectURL(imageUrl);
  }, [imageUrl]);

  useEffect(() => {
    setFailed(false);
  }, [imageUrl]);

  if (imageUrl === null || failed) return <BrushTipThumbnail tip={resolvePresetTip(preset)} />;
  return (
    <img
      src={imageUrl}
      alt=""
      draggable={false}
      onError={() => setFailed(true)}
      style={{ width: THUMB_SIZE, height: THUMB_SIZE }}
      className="block object-contain"
    />
  );
};

/** Ignores a failed library command here: the store keeps the message and the notes show it. */
const ignoreFailure = (): undefined => undefined;

export const BrushLibraryContent: FC<BrushLibraryContentProps> = ({
  onOpenSettings,
}) => {
  const [query, setQuery] = useState("");
  const [pendingRemoveId, setPendingRemoveId] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const {
    activePresetId,
    setActivePresetId,
    brushSettingsRevision,
  } = useDocumentStore();
  const tweaks = useStore(brushPresetStore, (s) => s.tweaks);
  const library = useStore(brushLibraryStore);

  // Read loaded presets from drawing engine
  const [presets, setPresets] = useState<readonly BrushPreset[]>(() =>
    globalDrawingEngine.getLoadedPresets?.() ?? []
  );

  const refreshPresets = () => {
    const loaded = globalDrawingEngine.getLoadedPresets?.() ?? [];
    setPresets([...loaded]);
    const active = globalDrawingEngine.getActiveBrush?.();
    if (active) {
      setActivePresetId(active.presetId);
    }
  };

  // Refresh whenever presets or brushSettingsRevision updates
  useEffect(() => {
    refreshPresets();
  }, [brushSettingsRevision]);

  useEffect(() => {
    void loadBrushLibrary();
  }, []);

  const handleSelectBrush = (preset: BrushPreset) => {
    globalDrawingEngine.setActiveBrush(preset);
    setActivePresetId(preset.presetId);
  };

  const handleRowKeyDown = (e: KeyboardEvent<HTMLDivElement>, preset: BrushPreset) => {
    if (e.target !== e.currentTarget) return;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      handleSelectBrush(preset);
    }
  };

  const handleOpenStudioForBrush = (preset: BrushPreset) => {
    handleSelectBrush(preset);
    onOpenSettings?.(preset);
  };

  const handleFileImport = async (e: ChangeEvent<HTMLInputElement>) => {
    const files = e.target.files;
    if (!files || files.length === 0) return;
    await importBrushFiles(Array.from(files));
    if (fileInputRef.current) {
      fileInputRef.current.value = "";
    }
  };

  const importError = useStore(brushNoticeStore, (s) => s.importError);
  const loadNotice = useStore(brushNoticeStore, (s) => s.loadNotice);
  const libraryError = useStore(brushLibraryStore, (s) => s.error);
  const hasComingSoon = loadNotice !== null && !loadNotice.engineSupported;
  const hasNotice = importError !== null || hasComingSoon || libraryError !== null;
  useEffect(() => {
    triggerNativeUiRectsSync();
  }, [hasNotice]);

  useEffect(() => {
    triggerNativeUiRectsSync();
  }, [pendingRemoveId]);

  const dismissNotice = () => {
    brushNoticeStore.getState().setImportError(null);
    brushNoticeStore.getState().setLoadNotice(null);
    brushLibraryStore.getState().setError(null);
  };

  const isSearching = normaliseQuery(query) !== "";
  const groups = groupLibraryPresets(presets, library, query);

  const toggleGroup = (group: LibraryGroup) => {
    const isOpen = isGroupOpen(group.id, library.collapsed, isSearching);
    void brushLibraryStore.getState().setCollapsed(group.id, isOpen).catch(ignoreFailure).finally(triggerNativeUiRectsSync);
  };

  const toggleFavourite = (preset: BrushPreset) => {
    const isFavourite = library.favourites.includes(preset.presetId);
    void brushLibraryStore.getState().setFavourite(preset.presetId, !isFavourite).catch(ignoreFailure);
  };

  const removeBundle = async (folder: LibraryFolderWire) => {
    setPendingRemoveId(null);
    try {
      await brushLibraryStore.getState().removeBundle(folder.id);
      await refreshBrushLibrary();
    } catch {
      // The store keeps the message; the notes show it.
    }
  };

  const renderRow = (preset: BrushPreset) => {
    const isActive = preset.presetId === activePresetId;
    const isDirty = preset.presetId in tweaks;
    const isFavourite = library.favourites.includes(preset.presetId);
    const isSupported = preset.engineSupported !== false;

    return (
      <div
        key={preset.presetId}
        role="option"
        aria-selected={isActive}
        tabIndex={0}
        onClick={() => handleSelectBrush(preset)}
        onKeyDown={(e) => handleRowKeyDown(e, preset)}
        className={`group flex items-center gap-3 min-w-0 min-h-14 p-2.5 rounded-xl border transition-colors cursor-pointer outline-none focus-visible:ring-2 focus-visible:ring-blue-500/60 ${
          isActive
            ? "bg-blue-50/90 dark:bg-blue-950/40 border-blue-500/50 text-blue-950 dark:text-blue-100 shadow-sm"
            : "bg-white/60 dark:bg-zinc-800/25 border-zinc-200/60 dark:border-white/5 hover:border-zinc-300 dark:hover:border-zinc-700 hover:bg-zinc-100/70 dark:hover:bg-zinc-800/50 text-zinc-800 dark:text-zinc-200"
        }`}
      >
        {/* Column 1: the brush's own image (fixed) */}
        <div style={{ width: THUMB_SIZE, height: THUMB_SIZE }} className="flex items-center justify-center rounded-lg bg-zinc-100 dark:bg-zinc-800/90 shrink-0 border border-zinc-200/60 dark:border-white/5 overflow-hidden shadow-xs">
          <PresetThumbnail preset={preset} />
        </div>

        {/* Column 2: full name on top, stroke preview under it (flexible) */}
        <div className="flex flex-col gap-1 min-w-0 flex-1">
          <div className="flex items-start gap-1.5 min-w-0">
            <span className="text-xs font-semibold break-words min-w-0 leading-tight">
              {preset.displayName}
            </span>
            {isDirty && (
              <span
                title="Modified: not saved to the brush file yet"
                className="w-1.5 h-1.5 rounded-full bg-amber-500 shrink-0 shadow-xs"
              />
            )}
          </div>
          {/* Stroke preview from the Rust engine, or a label for brushes that cannot be painted yet */}
          <div className="flex items-center min-w-0 max-w-full opacity-85 group-hover:opacity-100 transition-opacity">
          {isSupported ? (
            <BrushLibraryPreview presetId={preset.presetId} cssWidth={PREVIEW_CSS_WIDTH} cssHeight={PREVIEW_CSS_HEIGHT} />
          ) : (
            <span
              style={{ width: PREVIEW_CSS_WIDTH, height: PREVIEW_CSS_HEIGHT }}
              className="flex items-center justify-center rounded bg-amber-50 dark:bg-amber-950/30 text-[11px] font-semibold text-amber-700 dark:text-amber-300"
            >
              Coming soon
            </span>
          )}
          </div>
        </div>

        {/* Column 3: favourite star */}
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            toggleFavourite(preset);
          }}
          aria-pressed={isFavourite}
          aria-label={isFavourite ? `Remove ${preset.displayName} from favourites` : `Add ${preset.displayName} to favourites`}
          title={isFavourite ? "Remove from favourites" : "Add to favourites"}
          className={`p-2 rounded-lg transition-colors cursor-pointer shrink-0 ${
            isFavourite
              ? "text-amber-500 hover:bg-zinc-200/60 dark:hover:bg-zinc-700/60"
              : "text-zinc-400 hover:text-amber-500 hover:bg-zinc-200/60 dark:hover:bg-zinc-700/60"
          }`}
        >
          <Star className={`w-4 h-4 ${isFavourite ? "fill-current" : ""}`} />
        </button>

        {/* Column 4: revert (icon, only for the modified active brush; slot always reserved) and settings */}
        <div className="flex items-center shrink-0 w-8">
          {isActive && isDirty && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                revertBrush();
              }}
              title="Revert to saved brush"
              aria-label="Revert to saved brush"
              className="p-2 rounded-lg text-amber-600 hover:bg-zinc-200/60 dark:text-amber-400 dark:hover:bg-zinc-700/60 transition-colors cursor-pointer"
            >
              <RotateCcw className="w-4 h-4" />
            </button>
          )}
        </div>
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            handleOpenStudioForBrush(preset);
          }}
          title={`Configure ${preset.displayName} in Brush Studio`}
          aria-label={`Configure ${preset.displayName}`}
          className="p-2 rounded-lg text-zinc-400 hover:text-blue-600 hover:bg-zinc-200/60 dark:hover:text-blue-400 dark:hover:bg-zinc-700/60 transition-colors cursor-pointer shrink-0"
        >
          <Settings2 className="w-4 h-4" />
        </button>
      </div>
    );
  };

  const renderFolder = (group: LibraryGroup, folder: LibraryFolderWire | undefined) => {
    const isOpen = isGroupOpen(group.id, library.collapsed, isSearching);
    const listId = `brush-folder-${group.id}`;
    const showList = isOpen && group.presets.length > 0;
    const isPendingRemove = pendingRemoveId === group.id;
    const FolderIcon = isOpen ? FolderOpen : Folder;
    const Chevron = isOpen ? ChevronDown : ChevronRight;

    return (
      <section key={group.id} data-library-group={group.id} className="flex flex-col gap-1.5">
        <div className="flex items-center gap-1 min-w-0">
          <button
            type="button"
            onClick={() => toggleGroup(group)}
            disabled={isSearching}
            aria-expanded={isOpen}
            aria-controls={showList ? listId : undefined}
            title={isSearching ? "Clear the search to collapse folders" : isOpen ? `Collapse ${group.name}` : `Expand ${group.name}`}
            className="flex flex-1 min-w-0 items-center gap-2 px-2 py-2 rounded-lg text-left text-xs font-semibold text-zinc-700 dark:text-zinc-200 hover:bg-zinc-200/60 dark:hover:bg-zinc-800 disabled:hover:bg-transparent disabled:cursor-default cursor-pointer transition-colors"
          >
            <Chevron className="w-4 h-4 shrink-0 text-zinc-400" aria-hidden="true" />
            <FolderIcon className="w-4 h-4 shrink-0 text-blue-500" aria-hidden="true" />
            <span className="truncate min-w-0">{group.name}</span>
            <span className="ml-auto pl-2 text-[10px] font-medium text-zinc-400 dark:text-zinc-500 shrink-0">{group.presets.length}</span>
          </button>
          {folder?.kind === "bundle" && (
            <button
              type="button"
              onClick={() => setPendingRemoveId(isPendingRemove ? null : group.id)}
              title={`Remove the ${group.name} bundle`}
              aria-label={`Remove the ${group.name} bundle`}
              className="p-2 rounded-lg text-zinc-400 hover:text-red-600 hover:bg-zinc-200/60 dark:hover:text-red-400 dark:hover:bg-zinc-700/60 transition-colors cursor-pointer shrink-0"
            >
              <Trash2 className="w-4 h-4" />
            </button>
          )}
        </div>

        {isPendingRemove && folder && (
          <div role="group" aria-label={`Confirm removing ${group.name}`} className="mx-1 flex flex-col gap-2 rounded-lg border border-red-200 dark:border-red-900/60 bg-red-50/70 dark:bg-red-950/30 p-2.5 text-[11px] text-zinc-700 dark:text-zinc-200">
            <p className="break-words min-w-0">
              Remove the <span className="font-semibold">{group.name}</span> bundle? Its {group.presets.length} brushes move to the .deleted folder.
            </p>
            <div className="flex gap-2 justify-end">
              <button type="button" onClick={() => setPendingRemoveId(null)} className="px-3 py-1.5 rounded-md text-xs font-medium text-zinc-600 dark:text-zinc-300 hover:bg-zinc-200/60 dark:hover:bg-zinc-700/60 cursor-pointer">
                Cancel
              </button>
              <button type="button" onClick={() => void removeBundle(folder)} className="px-3 py-1.5 rounded-md text-xs font-semibold text-white bg-red-600 hover:bg-red-700 cursor-pointer">
                Remove bundle
              </button>
            </div>
          </div>
        )}

        {isOpen && group.presets.length === 0 && (
          <p className="px-2 pb-1 text-[11px] text-zinc-400 dark:text-zinc-500">Empty folder</p>
        )}
        {showList && (
          <div id={listId} role="listbox" aria-label={group.name} className="flex flex-col gap-1.5 pl-3">
            {group.presets.map(renderRow)}
          </div>
        )}
      </section>
    );
  };

  const folderFor = (group: LibraryGroup): LibraryFolderWire | undefined =>
    library.folders.find((folder) => folder.id === group.id);

  return (
    <div className="flex flex-col h-full w-full select-none overflow-hidden">
      {/* Search */}
      <div className="relative flex items-center p-2.5 border-b border-zinc-200 dark:border-white/5 shrink-0 bg-zinc-50/50 dark:bg-zinc-900/30">
        <Search className="absolute left-5 w-3.5 h-3.5 text-zinc-400 pointer-events-none" aria-hidden="true" />
        <input
          type="text"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") setQuery("");
          }}
          placeholder="Search brushes"
          aria-label="Search brushes"
          className="w-full min-w-0 pl-8 pr-8 py-1.5 rounded-lg text-xs text-zinc-800 dark:text-zinc-100 bg-white dark:bg-zinc-800/60 border border-zinc-200 dark:border-white/5 placeholder:text-zinc-400 outline-none focus-visible:ring-2 focus-visible:ring-blue-500/60"
        />
        {query !== "" && (
          <button
            type="button"
            onClick={() => setQuery("")}
            aria-label="Clear search"
            title="Clear search"
            className="absolute right-4 p-1 rounded-md text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200 cursor-pointer"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        )}
      </div>

      {/* Folders of preset rows: [image][name + stroke preview][favourite][revert][settings] */}
      <div className="studio-scrollbar flex-1 min-h-0 overflow-y-auto overflow-x-hidden p-2.5 flex flex-col gap-3">
        {groups.length === 0 ? (
          <div className="flex flex-col items-center justify-center h-48 text-center text-zinc-400 text-xs">
            <Brush className="w-8 h-8 mb-2 text-zinc-300 dark:text-zinc-600" />
            <span>{isSearching ? `No brushes match “${query.trim()}”` : "No brushes yet"}</span>
          </div>
        ) : (
          groups.map((group) => renderFolder(group, folderFor(group)))
        )}
      </div>

      {/* Notes after a pick, an import or a library change: why a brush is coming soon, or why something failed */}
      {hasNotice && (
        <div
          data-native-ui="brush-notice"
          role="status"
          onPointerDown={(e) => e.stopPropagation()}
          className="mx-2.5 mb-2 max-w-full overflow-hidden rounded-lg border border-zinc-200 dark:border-white/10 bg-white dark:bg-zinc-800/80 p-2 text-[11px] text-zinc-700 dark:text-zinc-200 shadow-xs"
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
      )}

      {/* Footer Bar: Import Action */}
      <div className="p-2.5 border-t border-zinc-200 dark:border-white/5 bg-zinc-50/50 dark:bg-zinc-900/40 shrink-0">
        <input
          ref={fileInputRef}
          type="file"
          accept=".kpp,.bundle,.abr"
          multiple
          onChange={handleFileImport}
          className="hidden"
        />
        <button
          type="button"
          onClick={() => fileInputRef.current?.click()}
          className="w-full py-2 px-3 rounded-lg flex items-center justify-center gap-2 text-xs font-medium text-zinc-700 dark:text-zinc-200 bg-white dark:bg-zinc-800/60 border border-zinc-200 dark:border-white/5 hover:bg-zinc-100 dark:hover:bg-zinc-800 active:scale-98 transition-all cursor-pointer shadow-xs"
        >
          <Upload className="w-3.5 h-3.5 text-blue-500" />
          <span>Import Brushes (.kpp, .bundle)</span>
        </button>
      </div>
    </div>
  );
};
