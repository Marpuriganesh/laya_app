import { useEffect, type ReactNode, type FC } from "react";
import { X, GripHorizontal } from "lucide-react";
import { useDraggableWindow } from "@/ui/hooks/useDraggableWindow";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";

export interface FloatingWindowPanelProps {
  id?: string;
  title: string;
  icon?: ReactNode;
  isOpen: boolean;
  onClose: () => void;
  width?: number;
  height?: number | (() => number);
  initialOffset?: { x: number; y: number };
  anchorClassName?: string;
  /** Right inset in px matching anchorClassName (right-4 = 16, right-6 = 24). Defaults to 16 */
  anchorRight?: number;
  zIndex?: number;
  headerActions?: ReactNode;
  /** Quiet header: no grip, icon or divider, 20px corners, small close X. Used by the Layers panel. */
  plainHeader?: boolean;
  children: ReactNode;
}

/**
 * Reusable Floating Window Panel
 * Fluid dragging, soft magnetic edge boundaries, navbar collision barrier,
 * and double-click to reset position.
 */
export const FloatingWindowPanel: FC<FloatingWindowPanelProps> = ({
  title,
  icon,
  isOpen,
  onClose,
  width = 320,
  height = 480,
  initialOffset = { x: 0, y: 0 },
  anchorClassName = "fixed right-4 top-16",
  anchorRight = 16,
  zIndex = 40,
  headerActions,
  plainHeader = false,
  children,
}) => {
  const { headerProps, windowStyle, windowRef } = useDraggableWindow({
    initialOffset,
    windowWidth: width,
    windowHeight: height,
    margin: 16,
    anchorRight,
    magneticBand: 24,
    snapDistance: 45,
  });

  // Native overlay rects must follow open/close and the snap transition (translate 0.36s) end.
  useEffect(() => {
    triggerNativeUiRectsSync();
  }, [isOpen]);

  if (!isOpen) return null;

  return (
    <div
      ref={windowRef}
      role="dialog"
      data-native-ui="floating-panel"
      onTransitionEnd={triggerNativeUiRectsSync}
      className={`${anchorClassName} ${plainHeader ? "rounded-[20px]" : "rounded-xl"} bg-white/95 dark:bg-zinc-900/95 border border-zinc-200 dark:border-white/5 text-zinc-900 dark:text-zinc-100 shadow-2xl flex flex-col overflow-hidden backdrop-blur-md select-none animate-in fade-in zoom-in-95 duration-100 transition-colors`}
      style={{
        width: `${width}px`,
        zIndex,
        // Keep the whole panel inside the viewport minus the navbar and bottom margin, so the header stays reachable.
        maxHeight: "calc(100vh - 80px)",
        ...windowStyle,
      }}
    >
      {/* Draggable Header */}
      <div
        {...headerProps}
        title="Drag to reposition • Double-click to reset"
        className={
          plainHeader
            ? "flex items-center justify-between px-[18px] pt-3.5 pb-2.5 cursor-grab active:cursor-grabbing select-none"
            : "flex items-center justify-between px-4 py-3 border-b border-zinc-200 dark:border-white/5 cursor-grab active:cursor-grabbing bg-zinc-50/60 hover:bg-zinc-100/60 dark:bg-zinc-800/40 dark:hover:bg-zinc-800/60 transition-colors group"
        }
      >
        {plainHeader ? (
          <div className="pointer-events-none text-base font-semibold text-zinc-900 dark:text-[#F2F2F3]">{title}</div>
        ) : (
          <div className="flex items-center gap-2 pointer-events-none">
            <GripHorizontal className="w-3.5 h-3.5 text-zinc-400 dark:text-zinc-500 group-hover:text-zinc-600 dark:group-hover:text-zinc-400 transition-colors" />
            {icon}
            <span className="text-xs font-semibold text-zinc-800 dark:text-zinc-100">{title}</span>
          </div>
        )}

        {/* Header Action Controls */}
        <div className="flex items-center gap-1">
          {headerActions}

          {/* Close Window */}
          <button
            type="button"
            onClick={onClose}
            title="Close panel"
            aria-label={`Close ${title}`}
            className={
              plainHeader
                ? "p-1 rounded-md text-zinc-400 hover:text-zinc-700 hover:bg-zinc-200 dark:text-zinc-500 dark:hover:text-zinc-200 dark:hover:bg-white/10 transition-colors cursor-pointer"
                : "p-1 rounded-md text-zinc-500 hover:text-zinc-900 hover:bg-zinc-200 dark:text-zinc-400 dark:hover:text-zinc-100 dark:hover:bg-zinc-800/80 transition-colors cursor-pointer"
            }
          >
            <X className={plainHeader ? "w-3.5 h-3.5" : "w-4 h-4"} />
          </button>
        </div>
      </div>

      {/* Panel Content Body */}
      <div className="flex-1 min-h-0 overflow-y-auto overflow-x-hidden bg-white/95 dark:bg-zinc-900/95 transition-colors">
        {children}
      </div>
    </div>
  );
};
