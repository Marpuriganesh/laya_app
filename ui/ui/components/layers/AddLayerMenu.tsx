import { useEffect, useRef, useState, type FC } from "react";
import { Plus } from "lucide-react";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";

/** Header plus button. Opens a small menu: Raster layer / Vector layer. */
export const AddLayerMenu: FC = () => {
  const { addLayer, addVectorLayer } = useDocumentStore();
  const [isOpen, setIsOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    triggerNativeUiRectsSync();
  }, [isOpen]);

  // Close on outside pointer down or Escape.
  useEffect(() => {
    if (!isOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (!rootRef.current?.contains(e.target as Node)) setIsOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setIsOpen(false);
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [isOpen]);

  const pick = (add: () => void) => {
    add();
    setIsOpen(false);
  };

  return (
    <div ref={rootRef} className="relative" onPointerDown={(e) => e.stopPropagation()}>
      <button
        type="button"
        onClick={() => setIsOpen((open) => !open)}
        aria-label="Add layer"
        title="Add layer"
        aria-haspopup="menu"
        aria-expanded={isOpen}
        className="rounded-md p-1 text-zinc-600 hover:bg-zinc-200 hover:text-zinc-900 dark:text-[#F2F2F3] dark:hover:bg-white/10 transition-colors cursor-pointer"
      >
        <Plus className="w-4 h-4" />
      </button>
      {isOpen && (
        <div
          role="menu"
          aria-label="New layer"
          className="absolute right-0 top-full z-20 mt-1 w-36 overflow-hidden rounded-xl border border-zinc-200 bg-white p-1 shadow-xl dark:border-white/10 dark:bg-[#29292D]"
        >
          <button
            type="button"
            role="menuitem"
            onClick={() => pick(addLayer)}
            className="w-full rounded-lg px-2.5 py-1.5 text-left text-xs font-medium text-zinc-800 hover:bg-zinc-100 dark:text-[#F2F2F3] dark:hover:bg-white/10"
          >
            Raster layer
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={() => pick(addVectorLayer)}
            className="w-full rounded-lg px-2.5 py-1.5 text-left text-xs font-medium text-zinc-800 hover:bg-zinc-100 dark:text-[#F2F2F3] dark:hover:bg-white/10"
          >
            Vector layer
          </button>
        </div>
      )}
    </div>
  );
};
