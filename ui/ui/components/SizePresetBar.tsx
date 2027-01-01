import { useRef, type FC, type KeyboardEvent, type MouseEvent, type PointerEvent } from "react";
import { Plus } from "lucide-react";
import { MAX_SIZE_PRESETS } from "@/ui/components/brushSizePresets";

/** Hold this long to remove a preset. */
const LONG_PRESS_MS = 500;
/** Largest preview dot in a preset circle; bigger presets are drawn at this size. */
const PRESET_DOT_MAX_PX = 28;
const PRESET_DOT_MIN_PX = 3;

export interface SizePresetBarProps {
  presets: readonly number[];
  selectedSize: number;
  onApply: (size: number) => void;
  onRemove: (size: number) => void;
  onSave: () => void;
  /** true while a press is in progress, false once it ends (tap, long press, or cancel). */
  onPressChange: (pressing: boolean) => void;
}

/** Dot drawn inside a preset circle: the real px size, capped so it fits the circle. */
function presetDotPx(size: number): number {
  return Math.max(PRESET_DOT_MIN_PX, Math.min(PRESET_DOT_MAX_PX, size));
}

/**
 * Pill of size presets. Tap applies, long press or Delete or right-click removes,
 * and "+" saves the current size. Pointer presses report through onPressChange so the
 * popout idle timer waits until the press is over.
 */
export const SizePresetBar: FC<SizePresetBarProps> = ({
  presets,
  selectedSize,
  onApply,
  onRemove,
  onSave,
  onPressChange,
}) => {
  const canSave = presets.length < MAX_SIZE_PRESETS;
  const longPressTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  // Set when a long press removed the preset, so the click that follows the release is ignored.
  const longPressFiredRef = useRef(false);

  const clearLongPressTimer = () => {
    if (longPressTimerRef.current !== null) {
      clearTimeout(longPressTimerRef.current);
      longPressTimerRef.current = null;
    }
  };

  const endPress = () => {
    clearLongPressTimer();
    onPressChange(false);
  };

  const handlePointerDown = (size: number) => (event: PointerEvent<HTMLButtonElement>) => {
    if (event.button !== 0) return;
    longPressFiredRef.current = false;
    onPressChange(true);
    clearLongPressTimer();
    longPressTimerRef.current = setTimeout(() => {
      longPressTimerRef.current = null;
      longPressFiredRef.current = true;
      // The button unmounts on removal, so the press ends here rather than on pointer up.
      onPressChange(false);
      onRemove(size);
    }, LONG_PRESS_MS);
  };

  const handleClick = (size: number) => () => {
    if (longPressFiredRef.current) {
      longPressFiredRef.current = false;
      return;
    }
    onApply(size);
  };

  const handleKeyDown = (size: number) => (event: KeyboardEvent<HTMLButtonElement>) => {
    if (event.key !== "Delete") return;
    event.preventDefault();
    onRemove(size);
  };

  const handleContextMenu = (size: number) => (event: MouseEvent<HTMLButtonElement>) => {
    event.preventDefault();
    onRemove(size);
  };

  return (
    <div
      role="group"
      aria-label="Brush size presets"
      className="flex w-full flex-wrap items-start justify-center gap-x-1.5 gap-y-2 rounded-2xl border border-zinc-200 bg-zinc-100 p-2 dark:border-white/5 dark:bg-zinc-800"
    >
      {presets.map((size) => {
        const isSelected = size === selectedSize;
        const dotPx = presetDotPx(size);
        return (
          <div key={size} className="flex w-9 flex-col items-center gap-0.5">
            <button
              type="button"
              aria-label={`Apply brush size ${size} px`}
              aria-pressed={isSelected}
              title={`${size} px — click to use, hold or Delete to remove`}
              onPointerDown={handlePointerDown(size)}
              onPointerUp={endPress}
              onPointerLeave={endPress}
              onPointerCancel={endPress}
              onClick={handleClick(size)}
              onKeyDown={handleKeyDown(size)}
              onContextMenu={handleContextMenu(size)}
              className={`flex h-8 w-8 items-center justify-center rounded-full transition-colors active:scale-95 ${
                isSelected
                  ? "bg-zinc-200 ring-1 ring-zinc-400 dark:bg-zinc-700 dark:ring-zinc-500"
                  : "hover:bg-zinc-200 dark:hover:bg-zinc-700"
              }`}
            >
              <span
                aria-hidden="true"
                className="block rounded-full bg-zinc-700 dark:bg-zinc-200"
                style={{ width: dotPx, height: dotPx }}
              />
            </button>
            <span aria-hidden="true" className="font-mono text-[10px] leading-none text-zinc-500 dark:text-zinc-400">
              {size}
            </span>
          </div>
        );
      })}

      <div className="flex w-9 flex-col items-center gap-0.5">
        <button
          type="button"
          aria-label="Save current size as preset"
          title={canSave ? `Save ${selectedSize} px as a preset` : `Presets are full (${MAX_SIZE_PRESETS} max)`}
          disabled={!canSave}
          onClick={onSave}
          className="flex h-8 w-8 items-center justify-center rounded-full border border-zinc-300 text-zinc-700 hover:bg-zinc-200 active:scale-95 disabled:opacity-40 disabled:hover:bg-transparent active:disabled:scale-100 dark:border-white/10 dark:text-zinc-200 dark:hover:bg-zinc-700"
        >
          <Plus className="h-4 w-4" aria-hidden="true" />
        </button>
        <span aria-hidden="true" className="font-mono text-[10px] leading-none text-zinc-500 dark:text-zinc-400">
          Save
        </span>
      </div>
    </div>
  );
};
