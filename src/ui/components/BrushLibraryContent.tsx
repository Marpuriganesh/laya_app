/**
 * Brush Library Content
 * Displays categorized brush presets as rows with a brush tip thumbnail,
 * name and subtitle, a live S-curve stroke preview, and a settings button
 * that opens the Brush Studio for that brush.
 * Also supports importing Krita bundles and presets (through the Rust importer).
 */

import { useState, useRef, useEffect, type FC, type ChangeEvent, type KeyboardEvent } from "react";
import {
  Brush,
  Settings2,
  Upload,
  RotateCcw,
  X,
} from "lucide-react";
import { useStore } from "zustand";
import { brushPresetStore, importBrushFiles, revertBrush } from "@/ui/stores/saved_brushes";
import { brushNoticeStore } from "@/ui/stores/brush_import";
import { globalDrawingEngine } from "@/engine/drawing_engine_instance";
import { BrushStrokePreview } from "@/ui/components/BrushStrokePreview";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";
import { useTheme } from "@/ui/theme/ThemeProvider";
import type { BrushPreset, BrushTip, GeneratedBrushTip } from "@/types/brush";

export interface BrushLibraryContentProps {
  onOpenSettings?: (preset: BrushPreset) => void;
}

const CATEGORIES = ["All", "Inking", "Pencils", "Painting", "Airbrush", "Imported"] as const;

/** Tip thumbnail square size in CSS pixels. */
const TIP_THUMB_SIZE = 28;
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

/** A short bulleted list under a title. Shows the first few lines and a count for the rest. */
const NoteList: FC<{ title: string; lines: readonly string[] }> = ({ title, lines }) => {
  const shown = lines.slice(0, 5);
  return (
    <div className="min-w-0">
      <p className="font-medium">{title}</p>
      <ul className="list-disc pl-4">
        {shown.map((line, index) => (
          <li key={`${index}-${line}`} className="break-words min-w-0">
            {line}
          </li>
        ))}
        {lines.length > shown.length && <li>and {lines.length - shown.length} more</li>}
      </ul>
    </div>
  );
};

export const BrushLibraryContent: FC<BrushLibraryContentProps> = ({
  onOpenSettings,
}) => {
  const [activeCategory, setActiveCategory] = useState<string>("All");
  const fileInputRef = useRef<HTMLInputElement>(null);
  const {
    activePresetId,
    setActivePresetId,
    brushSettingsRevision,
  } = useDocumentStore();
  const tweaks = useStore(brushPresetStore, (s) => s.tweaks);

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

  const importWarnings = useStore(brushNoticeStore, (s) => s.importWarnings);
  const loadNotice = useStore(brushNoticeStore, (s) => s.loadNotice);
  const hasLoadNote = loadNotice !== null && (!loadNotice.engineSupported || loadNotice.ignored.length > 0);
  const hasNotice = importWarnings.length > 0 || hasLoadNote;
  useEffect(() => {
    triggerNativeUiRectsSync();
  }, [hasNotice]);

  const dismissNotice = () => {
    brushNoticeStore.getState().setImportWarnings([]);
    brushNoticeStore.getState().setLoadNotice(null);
  };

  const filteredPresets = presets.filter((p) => {
    if (activeCategory === "All") return true;
    return p.tags.some((tag) => tag.toLowerCase() === activeCategory.toLowerCase());
  });

  return (
    <div className="flex flex-col h-full w-full select-none overflow-hidden">
      {/* Category Filter Tabs */}
      <div className="flex items-center gap-1.5 p-2.5 border-b border-zinc-200 dark:border-white/5 overflow-x-auto no-scrollbar shrink-0 bg-zinc-50/50 dark:bg-zinc-900/30">
        {CATEGORIES.map((cat) => (
          <button
            key={cat}
            type="button"
            onClick={() => setActiveCategory(cat)}
            className={`px-3 py-1 rounded-full text-xs font-medium whitespace-nowrap transition-colors cursor-pointer ${
              activeCategory === cat
                ? "bg-blue-600 text-white shadow-sm"
                : "text-zinc-600 dark:text-zinc-400 hover:text-zinc-900 dark:hover:text-zinc-200 hover:bg-zinc-200/60 dark:hover:bg-zinc-800"
            }`}
          >
            {cat}
          </button>
        ))}
      </div>

      {/* Preset rows: [tip][name + subtitle][stroke preview][settings] */}
      <div
        role="listbox"
        aria-label="Brush presets"
        className="flex-1 overflow-y-auto p-2.5 flex flex-col gap-1.5"
      >
        {filteredPresets.length === 0 ? (
          <div className="flex flex-col items-center justify-center h-48 text-center text-zinc-400 text-xs">
            <Brush className="w-8 h-8 mb-2 text-zinc-300 dark:text-zinc-600" />
            <span>No brushes found in {activeCategory}</span>
          </div>
        ) : (
          filteredPresets.map((preset) => {
            const isActive = preset.presetId === activePresetId;
            const isDirty = preset.presetId in tweaks;

            return (
              <div
                key={preset.presetId}
                role="option"
                aria-selected={isActive}
                tabIndex={0}
                onClick={() => handleSelectBrush(preset)}
                onKeyDown={(e) => handleRowKeyDown(e, preset)}
                className={`group flex items-center gap-3 min-w-0 p-2.5 rounded-xl border transition-colors cursor-pointer outline-none focus-visible:ring-2 focus-visible:ring-blue-500/60 ${
                  isActive
                    ? "bg-blue-50/90 dark:bg-blue-950/40 border-blue-500/50 text-blue-950 dark:text-blue-100 shadow-sm"
                    : "bg-white/60 dark:bg-zinc-800/25 border-zinc-200/60 dark:border-white/5 hover:border-zinc-300 dark:hover:border-zinc-700 hover:bg-zinc-100/70 dark:hover:bg-zinc-800/50 text-zinc-800 dark:text-zinc-200"
                }`}
              >
                {/* Column 1: brush tip thumbnail (fixed) */}
                <div className="w-8 h-8 rounded-lg bg-zinc-100 dark:bg-zinc-800/90 flex items-center justify-center shrink-0 border border-zinc-200/60 dark:border-white/5 overflow-hidden shadow-xs">
                  <BrushTipThumbnail tip={resolvePresetTip(preset)} />
                </div>

                {/* Column 2: name + subtitle (flexible) */}
                <div className="flex flex-col min-w-0 flex-1">
                  <div className="flex items-center gap-1.5 min-w-0">
                    <span className="text-xs font-semibold truncate leading-tight">
                      {preset.displayName}
                    </span>
                    {isDirty && (
                      <span
                        title="Modified: not saved to the brush file yet"
                        className="w-1.5 h-1.5 rounded-full bg-amber-500 shrink-0 shadow-xs"
                      />
                    )}
                    {preset.engineSupported === false && (
                      <span className="text-[10px] font-medium text-amber-600 dark:text-amber-400 shrink-0">
                        Coming soon
                      </span>
                    )}
                  </div>
                  <div className="flex items-center gap-1 min-w-0 h-4 mt-0.5">
                    <span className="text-[10px] text-zinc-400 dark:text-zinc-500 truncate min-w-0">
                      {preset.tags.join(" • ")}
                    </span>
                  </div>
                </div>

                {/* Column 3: stroke preview (fixed width, same x in every row) */}
                <div className="hidden sm:flex items-center justify-center w-40 max-w-[40%] shrink-0 overflow-hidden opacity-85 group-hover:opacity-100 transition-opacity">
                  <BrushStrokePreview
                    preset={preset}
                    width={160}
                    height={34}
                  />
                </div>

                {/* Column 4: revert (icon, only for the modified active brush; slot always reserved) and settings */}
                <div className="flex items-center shrink-0 w-7">
                  {isActive && isDirty && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        revertBrush();
                      }}
                      title="Revert to saved brush"
                      aria-label="Revert to saved brush"
                      className="p-1.5 rounded-lg text-amber-600 hover:bg-zinc-200/60 dark:text-amber-400 dark:hover:bg-zinc-700/60 transition-colors cursor-pointer"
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
                  className="p-1.5 rounded-lg text-zinc-400 hover:text-blue-600 hover:bg-zinc-200/60 dark:hover:text-blue-400 dark:hover:bg-zinc-700/60 transition-colors cursor-pointer shrink-0"
                >
                  <Settings2 className="w-4 h-4" />
                </button>
              </div>
            );
          })
        )}
      </div>

      {/* Notes after a pick or an import: why a brush is coming soon, what was not applied, import warnings */}
      {hasNotice && (
        <div
          data-native-ui="brush-notice"
          role="status"
          onPointerDown={(e) => e.stopPropagation()}
          className="mx-2.5 mb-2 max-w-full overflow-hidden rounded-lg border border-zinc-200 dark:border-white/10 bg-white dark:bg-zinc-800/80 p-2 text-[11px] text-zinc-700 dark:text-zinc-200 shadow-xs"
        >
          <div className="flex items-start gap-2 min-w-0">
            <div className="flex flex-col gap-1 min-w-0 flex-1 max-h-40 overflow-y-auto">
              {loadNotice !== null && !loadNotice.engineSupported && (
                <p className="font-semibold text-amber-700 dark:text-amber-300">
                  Coming soon: this brush&apos;s engine is not available yet. Painting stays off until you pick another brush or the eraser.
                </p>
              )}
              {loadNotice !== null && loadNotice.ignored.length > 0 && (
                <NoteList
                  title={`Not applied from ${presets.find((p) => p.presetId === loadNotice.presetId)?.displayName ?? loadNotice.presetId}`}
                  lines={loadNotice.ignored}
                />
              )}
              {importWarnings.length > 0 && <NoteList title="Import warnings" lines={importWarnings} />}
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
