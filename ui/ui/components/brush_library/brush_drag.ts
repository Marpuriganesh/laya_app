/**
 * Drag a brush onto a folder in the rail. Uses pointer events, so a pen and a mouse work the same way.
 * A drag starts only after the pointer moves a few pixels, so a plain click still selects the brush. The folder under the
 * pointer is the closest element with `data-folder-drop="<folder id>"`.
 */

import type { PointerEvent as ReactPointerEvent } from "react";
import { useState } from "react";
import type { BrushPreset } from "@/types/brush";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";

/** Pixels the pointer must move before a press becomes a drag. */
export const DRAG_START_PX = 4;
/** The attribute on rail folders that accept a dropped brush. */
export const FOLDER_DROP_ATTRIBUTE = "data-folder-drop";

/** The folder id under a point on screen, or null. */
export function folderIdAt(x: number, y: number, doc: Document = document): string | null {
  const target = doc.elementFromPoint(x, y);
  return target?.closest(`[${FOLDER_DROP_ATTRIBUTE}]`)?.getAttribute(FOLDER_DROP_ATTRIBUTE) ?? null;
}

/** True once the pointer has moved far enough from where the press began. */
export function hasPassedDragThreshold(startX: number, startY: number, x: number, y: number): boolean {
  return Math.hypot(x - startX, y - startY) >= DRAG_START_PX;
}

export interface BrushDragState {
  presetId: string;
  name: string;
  x: number;
  y: number;
}

/** Swallows the click that follows a drag, so dropping a brush does not also select it. */
function swallowNextClick(): void {
  const swallow = (event: MouseEvent) => {
    event.stopPropagation();
    event.preventDefault();
  };
  window.addEventListener("click", swallow, { capture: true, once: true });
  window.setTimeout(() => window.removeEventListener("click", swallow, { capture: true }), 0);
}

/**
 * The drag of one brush at a time. `start` is called on a row's pointer down. `onDrop` gets the brush and the folder
 * it was released over.
 */
export function useBrushDrag(onDrop: (presetId: string, folderId: string) => void) {
  const [drag, setDrag] = useState<BrushDragState | null>(null);
  const [overFolderId, setOverFolderId] = useState<string | null>(null);

  const start = (event: ReactPointerEvent<HTMLElement>, preset: BrushPreset) => {
    // Presses on the row's buttons keep their own behaviour.
    if (event.button !== 0 || (event.target as HTMLElement).closest("button")) return;
    const pointerId = event.pointerId;
    const startX = event.clientX;
    const startY = event.clientY;
    let active = false;

    const finish = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      setDrag(null);
      setOverFolderId(null);
      triggerNativeUiRectsSync();
    };
    const move = (moveEvent: PointerEvent) => {
      if (moveEvent.pointerId !== pointerId) return;
      if (!active) {
        if (!hasPassedDragThreshold(startX, startY, moveEvent.clientX, moveEvent.clientY)) return;
        active = true;
        triggerNativeUiRectsSync();
      }
      setDrag({ presetId: preset.presetId, name: preset.displayName, x: moveEvent.clientX, y: moveEvent.clientY });
      setOverFolderId(folderIdAt(moveEvent.clientX, moveEvent.clientY));
    };
    const up = (upEvent: PointerEvent) => {
      if (upEvent.pointerId !== pointerId) return;
      const target = active ? folderIdAt(upEvent.clientX, upEvent.clientY) : null;
      if (active) swallowNextClick();
      finish();
      if (target !== null) onDrop(preset.presetId, target);
    };
    const cancel = (cancelEvent: PointerEvent) => {
      if (cancelEvent.pointerId === pointerId) finish();
    };

    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
  };

  return { drag, overFolderId, start };
}
