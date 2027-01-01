import type { FC, ReactNode } from "react";
import { Minus, Plus } from "lucide-react";
import { preventMouseFocus } from "./keepPointerFocus";

export interface SliderPopoutProps {
  /** Used for the native UI id: data-native-ui="sidebar-popout-<id>". */
  id: "size" | "opacity";
  title: string;
  valueText: string;
  /** Preview dab, sized and styled by the parent. */
  preview: ReactNode;
  decrementLabel: string;
  incrementLabel: string;
  onDecrement: () => void;
  onIncrement: () => void;
  /** Called on any press inside the popout, so the idle close timer restarts. */
  onActivity: () => void;
}

/**
 * Floating panel beside the rail, in the rail's panel style: title, preview strip,
 * then a single "- value +" row. Stops pointer propagation so
 * presses here never reach the rail or the canvas.
 */
export const SliderPopout: FC<SliderPopoutProps> = ({
  id,
  title,
  valueText,
  preview,
  decrementLabel,
  incrementLabel,
  onDecrement,
  onIncrement,
  onActivity,
}) => (
  <div
    role="dialog"
    aria-label={title}
    data-native-ui={`sidebar-popout-${id}`}
    onPointerDown={(event) => {
      event.stopPropagation();
      onActivity();
    }}
    className="absolute left-full top-0 z-30 ml-3 w-48 overflow-hidden rounded-2xl border border-zinc-200 bg-white/90 p-3 text-zinc-900 shadow-2xl backdrop-blur-md dark:border-white/5 dark:bg-zinc-900/90 dark:text-[#F2F2F3] flex flex-col items-center gap-3 select-none"
  >
    <div className="w-full text-xs font-medium text-zinc-500 dark:text-zinc-400">{title}</div>

    <div className="flex h-20 w-full items-center justify-center rounded-xl bg-zinc-100 dark:bg-zinc-800">
      {preview}
    </div>

    <div className="flex w-full items-center justify-between gap-2">
      <button
        type="button"
        aria-label={decrementLabel}
        title={decrementLabel}
        onClick={onDecrement}
        onMouseDown={preventMouseFocus}
        className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-zinc-300 bg-zinc-100 hover:bg-zinc-200 active:scale-95 dark:border-white/5 dark:bg-zinc-800 dark:hover:bg-zinc-700"
      >
        <Minus className="h-4 w-4" aria-hidden="true" />
      </button>
      <div className="min-w-0 truncate font-mono text-lg font-semibold">{valueText}</div>
      <button
        type="button"
        aria-label={incrementLabel}
        title={incrementLabel}
        onClick={onIncrement}
        onMouseDown={preventMouseFocus}
        className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-zinc-300 bg-zinc-100 hover:bg-zinc-200 active:scale-95 dark:border-white/5 dark:bg-zinc-800 dark:hover:bg-zinc-700"
      >
        <Plus className="h-4 w-4" aria-hidden="true" />
      </button>
    </div>

  </div>
);
