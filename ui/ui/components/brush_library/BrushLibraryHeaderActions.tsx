/**
 * Brush library header buttons: search toggle, new brush in the selected folder, and import. Import opens the file picker
 * for .kpp, .bundle and .abr files and hands them to the same import path as before.
 */

import { useRef, type ChangeEvent, type FC } from "react";
import { Download, Plus, Search } from "lucide-react";
import { importBrushFiles } from "@/ui/stores/saved_brushes";

export interface BrushLibraryHeaderActionsProps {
  isSearchOpen: boolean;
  onToggleSearch: () => void;
  onNewBrush: () => void;
}

export const BrushLibraryHeaderActions: FC<BrushLibraryHeaderActionsProps> = ({ isSearchOpen, onToggleSearch, onNewBrush }) => {
  const fileInputRef = useRef<HTMLInputElement>(null);

  const handleFileImport = async (e: ChangeEvent<HTMLInputElement>) => {
    const files = e.target.files;
    if (!files || files.length === 0) return;
    await importBrushFiles(Array.from(files));
    if (fileInputRef.current) {
      fileInputRef.current.value = "";
    }
  };

  const iconButton = "rounded-md p-1 text-zinc-600 hover:bg-zinc-200 hover:text-zinc-900 dark:text-[#F2F2F3] dark:hover:bg-white/10 transition-colors cursor-pointer";

  return (
    <div className="flex items-center gap-1" onPointerDown={(e) => e.stopPropagation()}>
      <button
        type="button"
        onClick={onToggleSearch}
        aria-label="Search brushes"
        aria-pressed={isSearchOpen}
        title="Search brushes"
        className={`rounded-md p-1 transition-colors cursor-pointer ${
          isSearchOpen
            ? "text-blue-600 bg-zinc-200 dark:text-blue-400 dark:bg-zinc-700/60"
            : "text-zinc-600 hover:bg-zinc-200 hover:text-zinc-900 dark:text-[#F2F2F3] dark:hover:bg-white/10"
        }`}
      >
        <Search className="w-4 h-4" />
      </button>
      <button type="button" onClick={onNewBrush} aria-label="New brush in this folder" title="New brush in this folder" className={iconButton}>
        <Plus className="w-4 h-4" />
      </button>
      <input
        ref={fileInputRef}
        type="file"
        accept=".kpp,.bundle,.abr"
        multiple
        onChange={handleFileImport}
        className="hidden"
      />
      <button
        type="button"
        onClick={() => fileInputRef.current?.click()}
        aria-label="Import brushes"
        title="Import brushes (.kpp, .bundle, .abr)"
        className={iconButton}
      >
        <Download className="w-4 h-4" />
      </button>
    </div>
  );
};
