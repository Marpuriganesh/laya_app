import { useCallback, useRef } from "react";

/**
 * Pixels scrolled per wheel "line" when the device reports line-based deltas (mouse wheels).
 * Pixel-based deltas (trackpads) are used as-is.
 */
const WHEEL_LINE_PX = 16;

/** True when the element can still move in the direction of `deltaX` (negative = left). */
export function canScrollHorizontally(el: HTMLElement, deltaX: number): boolean {
  const maxScrollLeft = el.scrollWidth - el.clientWidth;
  if (deltaX < 0) return el.scrollLeft > 0;
  if (deltaX > 0) return el.scrollLeft < maxScrollLeft - 1;
  return false;
}

/**
 * Maps a vertical-only wheel gesture onto horizontal scrolling of `el`.
 * Returns true when the event was consumed, so the caller can stop the panel from scrolling.
 * Horizontal gestures (trackpad swipes with deltaX) are left to the browser.
 */
export function applyVerticalWheelAsHorizontal(el: HTMLElement, event: WheelEvent): boolean {
  if (event.deltaX !== 0 || event.deltaY === 0) return false;
  const pixelDeltaY = event.deltaMode === 1 ? event.deltaY * WHEEL_LINE_PX : event.deltaY;
  if (!canScrollHorizontally(el, pixelDeltaY)) return false;
  el.scrollLeft += pixelDeltaY;
  return true;
}

/**
 * Returns a stable ref binder that attaches a non-passive wheel listener once per element.
 * Non-passive is required so preventDefault() can stop the parent panel from scrolling.
 */
export function useHorizontalWheelBinder(): (el: HTMLElement | null) => void {
  const boundElementsRef = useRef<WeakSet<HTMLElement>>(new WeakSet());

  return useCallback((el: HTMLElement | null) => {
    if (!el || boundElementsRef.current.has(el)) return;
    boundElementsRef.current.add(el);
    el.addEventListener(
      "wheel",
      (event: WheelEvent) => {
        if (applyVerticalWheelAsHorizontal(el, event)) event.preventDefault();
      },
      { passive: false },
    );
  }, []);
}
