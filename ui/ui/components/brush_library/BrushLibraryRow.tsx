/**
 * One brush row: the brush's own icon on the left, then the name (one line, full name in the tooltip),
 * modified dot, favourite star, revert and Brush Studio buttons, and the stroke preview. The selected row is accent filled with a white stroke; other rows reveal their star and
 * settings buttons on hover or focus. A favourite keeps its gold star visible.
 */

import type { FC, KeyboardEvent, PointerEvent } from "react";
import { RotateCcw, Settings2, Star } from "lucide-react";
import { BrushLibraryPreview } from "@/ui/components/BrushLibraryPreview";
import { BrushLibraryThumbnail } from "@/ui/components/brush_library/BrushLibraryThumbnail";
import type { BrushPreset } from "@/types/brush";

/** Stroke preview size in CSS pixels. The row is 78px tall: name on top, stroke below. */
export const PREVIEW_CSS_WIDTH = 340;
export const PREVIEW_CSS_HEIGHT = 40;

/** Buttons on a row that is neither selected nor hovered/focused: hidden unless it is a favourite. */
const HIDDEN_UNTIL_ROW_ACTIVE = "opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 transition-opacity";

export interface BrushLibraryRowProps {
  preset: BrushPreset;
  isSelected: boolean;
  isDirty: boolean;
  isFavourite: boolean;
  onSelect: (preset: BrushPreset) => void;
  onToggleFavourite: (preset: BrushPreset) => void;
  onOpenStudio: (preset: BrushPreset) => void;
  onRevert: () => void;
  /** Pointer down on the row starts a drag onto a folder. */
  onDragStart?: (event: PointerEvent<HTMLElement>, preset: BrushPreset) => void;
}

export const BrushLibraryRow: FC<BrushLibraryRowProps> = ({
  preset,
  isSelected,
  isDirty,
  isFavourite,
  onSelect,
  onToggleFavourite,
  onOpenStudio,
  onRevert,
  onDragStart,
}) => {
  const isSupported = preset.engineSupported !== false;
  const name = preset.displayName;

  // Only the row itself handles Enter and Space; the buttons inside keep their own keys.
  const handleKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget) return;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onSelect(preset);
    }
  };

  const rowClass = isSelected
    ? "bg-blue-500 text-white shadow-sm"
    : "text-zinc-800 dark:text-zinc-200 hover:bg-zinc-100/70 dark:hover:bg-white/5 border-b border-zinc-200/60 dark:border-white/5 last:border-b-0";

  const starClass = isFavourite
    ? isSelected ? "text-white" : "text-amber-500"
    : `text-zinc-400 hover:text-amber-500 ${isSelected ? "" : HIDDEN_UNTIL_ROW_ACTIVE}`;

  const settingsClass = isSelected
    ? "text-white/90 hover:text-white"
    : `text-zinc-400 hover:text-blue-600 dark:hover:text-blue-400 ${HIDDEN_UNTIL_ROW_ACTIVE}`;

  return (
    <div
      role="option"
      aria-selected={isSelected}
      tabIndex={0}
      onClick={() => onSelect(preset)}
      onPointerDown={onDragStart ? (event) => onDragStart(event, preset) : undefined}
      onKeyDown={handleKeyDown}
      style={{ height: 78 }}
      className={`group relative flex items-center gap-2.5 min-w-0 px-3 rounded-xl cursor-pointer outline-none focus-visible:ring-2 focus-visible:ring-blue-500/60 transition-colors ${rowClass}`}
    >
      <BrushLibraryThumbnail preset={preset} dimmed={!isSupported} />

      <div className="flex flex-col gap-1 min-w-0 flex-1">
        <div className="flex items-center gap-1.5 min-w-0 pr-36">
          <span title={name} className="text-xs font-semibold truncate min-w-0 leading-tight">{name}</span>
          {isDirty && (
            <span title="Modified: not saved to the brush file yet" className="w-1.5 h-1.5 rounded-full bg-amber-500 shrink-0 shadow-xs" />
          )}
        </div>

        {isSupported ? (
          <BrushLibraryPreview
            presetId={preset.presetId}
            cssWidth={PREVIEW_CSS_WIDTH}
            cssHeight={PREVIEW_CSS_HEIGHT}
            onAccent={isSelected}
          />
        ) : (
          <span
            style={{ height: PREVIEW_CSS_HEIGHT }}
            className="flex w-full items-center justify-center min-w-0 rounded bg-amber-50 dark:bg-amber-950/30 text-[11px] font-semibold text-amber-700 dark:text-amber-300"
          >
            Coming soon
          </span>
        )}
      </div>

      <div className="absolute right-2 top-2 flex items-center gap-0.5" onClick={(e) => e.stopPropagation()}>
        {isSelected && isDirty && (
          <button
            type="button"
            onClick={onRevert}
            title="Revert to saved brush"
            aria-label="Revert to saved brush"
            className="p-1.5 rounded-lg text-amber-200 hover:bg-white/15 transition-colors cursor-pointer"
          >
            <RotateCcw className="w-4 h-4" />
          </button>
        )}
        <button
          type="button"
          onClick={() => onToggleFavourite(preset)}
          aria-pressed={isFavourite}
          aria-label={isFavourite ? `Remove ${name} from favourites` : `Add ${name} to favourites`}
          title={isFavourite ? "Remove from favourites" : "Add to favourites"}
          className={`p-1.5 rounded-lg hover:bg-black/5 dark:hover:bg-white/10 transition-colors cursor-pointer ${starClass}`}
        >
          <Star className={`w-4 h-4 ${isFavourite ? "fill-current" : ""}`} />
        </button>
        <button
          type="button"
          onClick={() => onOpenStudio(preset)}
          title={`Configure ${name} in Brush Studio`}
          aria-label={`Configure ${name}`}
          className={`p-1.5 rounded-lg hover:bg-black/5 dark:hover:bg-white/10 transition-colors cursor-pointer ${settingsClass}`}
        >
          <Settings2 className="w-4 h-4" />
        </button>
      </div>
    </div>
  );
};
