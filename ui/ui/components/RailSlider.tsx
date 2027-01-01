import { useRef, useState, type FC, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";
import {
  horizontalDistanceFromTrack,
  nextRatioFromDrag,
  ratioFromPointerY,
} from "@/ui/components/railSliderMath";
import { preventMouseFocus } from "./keepPointerFocus";

/** Track is w-4 (16px), so its half width is 8px. */
const TRACK_HALF_WIDTH_PX = 8;
/** Fill never gets shorter than this, so the handle dot always sits inside it. */
const FILL_MIN_HEIGHT_PX = 16;
const DOT_REST_PX = 8;
const DOT_DRAG_PX = 12;
/** Dot sits this far below the top of the fill. */
const DOT_TOP_PX = 4;

/** Keyboard deltas: arrows step 1 unit, Page keys step 10 units. */
const KEY_DELTAS: Partial<Record<string, number>> = {
  ArrowUp: 1,
  ArrowRight: 1,
  ArrowDown: -1,
  ArrowLeft: -1,
  PageUp: 10,
  PageDown: -10,
};

export interface RailSliderProps {
  /** aria-label, e.g. "Brush Size". */
  label: string;
  tooltipText: string;
  /** Normalized position 0..1 from the current value (used when not dragging). */
  ratio: number;
  valueNow: number;
  valueMin: number;
  valueMax: number;
  valueText: string;
  onRatioChange: (ratio: number) => void;
  /** Keyboard step in the slider's own units (px or %). */
  onStep: (delta: number) => void;
  onOpen: () => void;
  onDragChange: (dragging: boolean) => void;
  /** Popout shown beside the track while open; null when closed. */
  popout: ReactNode;
}

/**
 * Slim pill slider for the left rail. The whole track plus a margin is the hit area,
 * and pointer capture keeps a drag alive when the pointer leaves the rail sideways.
 * Sideways distance slows the drag (see railSliderMath); nothing about that is drawn.
 */
export const RailSlider: FC<RailSliderProps> = ({
  label,
  tooltipText,
  ratio,
  valueNow,
  valueMin,
  valueMax,
  valueText,
  onRatioChange,
  onStep,
  onOpen,
  onDragChange,
  popout,
}) => {
  const [isHovered, setIsHovered] = useState(false);
  // Continuous ratio while dragging; null when idle. Shown in place of the prop-derived ratio.
  const [dragRatio, setDragRatio] = useState<number | null>(null);
  // Ref is the source of truth inside pointer handlers (state may lag between events).
  const dragRef = useRef<{ ratio: number; lastY: number } | null>(null);
  const isDragging = dragRatio !== null;
  const shownRatio = dragRatio ?? ratio;
  const dotPx = isDragging ? DOT_DRAG_PX : DOT_REST_PX;

  const handlePointerDown = (event: PointerEvent<HTMLDivElement>) => {
    const hitArea = event.currentTarget;
    hitArea.setPointerCapture(event.pointerId);
    const rect = hitArea.getBoundingClientRect();
    const startRatio = ratioFromPointerY(event.clientY, rect.top, rect.height);
    dragRef.current = { ratio: startRatio, lastY: event.clientY };
    setDragRatio(startRatio);
    onDragChange(true);
    onRatioChange(startRatio);
    onOpen();
  };

  const handlePointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const sideways = horizontalDistanceFromTrack(
      event.clientX,
      rect.left + rect.width / 2,
      TRACK_HALF_WIDTH_PX
    );
    // Positive delta = pointer moved up. lastY advances every move so slow zones accumulate.
    const nextRatio = nextRatioFromDrag(drag.ratio, drag.lastY - event.clientY, rect.height, sideways);
    dragRef.current = { ratio: nextRatio, lastY: event.clientY };
    setDragRatio(nextRatio);
    onRatioChange(nextRatio);
  };

  const endDrag = (event: PointerEvent<HTMLDivElement>) => {
    if (!dragRef.current) return;
    dragRef.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    setDragRatio(null);
    onDragChange(false);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const delta = KEY_DELTAS[event.key];
    if (delta === undefined) return;
    event.preventDefault();
    onOpen();
    onStep(delta);
  };

  return (
    <div data-rail-slider="" className="relative flex flex-col items-center">
      {!popout && (isHovered || isDragging) && (
        <div className="absolute left-14 top-1/2 -translate-y-1/2 px-2.5 py-1 rounded-lg bg-zinc-900/95 dark:bg-zinc-800 text-white border border-zinc-700 dark:border-white/10 shadow-2xl whitespace-nowrap pointer-events-none z-30 text-xs font-mono font-medium">
          {tooltipText}
        </div>
      )}

      {/* Hit area: the slider box plus a 8px margin on every side (pseudo element, invisible). */}
      <div
        role="slider"
        tabIndex={0}
        aria-label={label}
        aria-valuenow={valueNow}
        aria-valuemin={valueMin}
        aria-valuemax={valueMax}
        aria-valuetext={valueText}
        onMouseDown={preventMouseFocus}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onKeyDown={handleKeyDown}
        onPointerEnter={() => setIsHovered(true)}
        onPointerLeave={() => setIsHovered(false)}
        title={tooltipText}
        className="relative w-9 h-28 flex items-center justify-center cursor-pointer touch-none rounded-full outline-none focus-visible:ring-2 focus-visible:ring-zinc-400 before:absolute before:-inset-2 before:content-['']"
      >
        <div className="w-4 h-full rounded-full bg-zinc-200 dark:bg-zinc-800 ring-1 ring-inset ring-black/10 dark:ring-white/10 relative overflow-hidden flex flex-col justify-end shadow-inner">
          <div
            className="relative w-full rounded-full bg-zinc-700 dark:bg-zinc-200"
            style={{ height: `max(${FILL_MIN_HEIGHT_PX}px, ${shownRatio * 100}%)` }}
          >
            <div
              aria-hidden="true"
              className="absolute left-1/2 -translate-x-1/2 rounded-full bg-[#BDBDC2] transition-[width,height] duration-100"
              style={{ top: DOT_TOP_PX, width: dotPx, height: dotPx }}
            />
          </div>
        </div>
      </div>

      {popout}
    </div>
  );
};
