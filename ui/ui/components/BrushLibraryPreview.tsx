/**
 * Brush library preview. Asks the Rust engine for a stroke preview only once the row is on screen,
 * then draws the returned pixels. Nothing is painted here.
 */

import { useEffect, useRef, useState, type FC } from "react";
import { useStore } from "zustand";
import { brushPreviewStore, requestBrushPreview } from "@/ui/stores/brush_preview_cache";
import { fittedPreviewWidth } from "@/ui/components/brush_library/preview_fit";

export interface BrushLibraryPreviewProps {
  presetId: string;
  /** Size in CSS pixels. The preview is requested at device-pixel size. */
  cssWidth: number;
  cssHeight: number;
  /** True on the accent-filled selected row: the stroke is drawn white there, in both themes. */
  onAccent?: boolean;
}

/**
 * Tailwind classes that turn the engine's dark ink white. Light theme on a normal row: no filter (dark ink).
 * Dark theme on a normal row: `invert`. The accent row is white in both themes, so it always inverts.
 */
export const previewInkClass = (onAccent: boolean): string => (onAccent ? "invert" : "dark:invert");

export const BrushLibraryPreview: FC<BrushLibraryPreviewProps> = ({ presetId, cssWidth, cssHeight, onAccent = false }) => {
  const containerRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [isOnScreen, setIsOnScreen] = useState(false);
  const [availableWidth, setAvailableWidth] = useState(0);
  const revision = useStore(brushPreviewStore, (state) => state.revision);
  const dpr = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;
  const fittedWidth = fittedPreviewWidth(cssWidth, availableWidth);
  const pixelWidth = Math.max(1, Math.round(fittedWidth * dpr));
  const pixelHeight = Math.max(1, Math.round(cssHeight * dpr));

  // Follow the space the row gives the preview, so a narrow popover shrinks the stroke instead of clipping it.
  useEffect(() => {
    const element = containerRef.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => setAvailableWidth(entry.contentRect.width));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  // Wait until the row is visible; the observer is dropped after the first hit.
  useEffect(() => {
    const element = containerRef.current;
    if (!element || isOnScreen) return;
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) {
        setIsOnScreen(true);
        observer.disconnect();
      }
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [isOnScreen]);

  useEffect(() => {
    if (!isOnScreen) return;
    let cancelled = false;
    void requestBrushPreview(presetId, pixelWidth, pixelHeight).then((pixels) => {
      const canvas = canvasRef.current;
      if (cancelled || !canvas || pixels === null) return;
      canvas.width = pixelWidth;
      canvas.height = pixelHeight;
      const ctx = canvas.getContext("2d");
      ctx?.putImageData(new ImageData(pixels, pixelWidth, pixelHeight), 0, 0);
    });
    return () => {
      cancelled = true;
    };
  }, [isOnScreen, presetId, pixelWidth, pixelHeight, revision]);

  return (
    <div ref={containerRef} style={{ height: cssHeight }} className="w-full min-w-0 overflow-hidden">
      {/* Transparent background: no box. Ink is dark, so it is inverted to white on dark themes and on the accent row. */}
      <canvas ref={canvasRef} style={{ width: fittedWidth, height: cssHeight }} className={`block ${previewInkClass(onAccent)}`} aria-hidden="true" />
    </div>
  );
};
