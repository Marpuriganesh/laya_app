import { useEffect } from "react";
import { globalRustBrushBridge } from "@/engine/brush/rust_brush_bridge";
import { isEditableElement } from "./useSpringLoadedToolShortcuts";
import { useDocumentStore } from "./useDocumentStore";

export interface ClearLayerKeyEventLike {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  target?: EventTarget | null;
  preventDefault?: () => void;
}

/** Keys that clear the active layer: Backspace (mac Delete) and Delete (mac Fn+Delete). */
const CLEAR_LAYER_KEYS = new Set(["Backspace", "Delete"]);

/**
 * Pure check for a keydown that should clear the active layer.
 * Returns false when the key must be left alone: wrong key, modifiers held, or typing in a field.
 * Modal/Brush Studio and locked/hidden state are checked by the caller and by Rust respectively.
 */
export function shouldClearActiveLayerOnKey(event: ClearLayerKeyEventLike): boolean {
  if (!CLEAR_LAYER_KEYS.has(event.key)) return false;
  if (event.ctrlKey || event.metaKey || event.altKey) return false;
  if (isEditableElement(event.target)) return false;
  return true;
}

/** Modal dialogs and Brush Studio block canvas editing, so the key must not clear the layer there. */
export function isCanvasKeyBlocked(): boolean {
  const state = useDocumentStore.getState();
  return state.activePopover === "newCanvas" || state.isBrushStudioOpen;
}

/**
 * Clears the active layer's pixels on Delete/Backspace. The pixel work happens in Rust;
 * this hook only forwards the key. Native undo does not exist, so the clear is not undoable.
 */
export function useClearActiveLayerShortcut(): void {
  useEffect(() => {
    if (typeof window === "undefined") return;

    const handleKeyDown = (e: KeyboardEvent) => {
      if (!shouldClearActiveLayerOnKey(e)) return;
      if (isCanvasKeyBlocked()) return;
      e.preventDefault();
      void globalRustBrushBridge.clearActiveLayer();
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, []);
}
