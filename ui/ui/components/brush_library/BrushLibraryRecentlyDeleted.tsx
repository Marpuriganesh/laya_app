/**
 * The "Recently deleted" list: each folder or bundle that was deleted, with its brush count and date. Restore puts it back.
 * Nothing here removes files: an entry stays until it is restored.
 */

import type { FC } from "react";
import { RotateCcw } from "lucide-react";
import type { DeletedEntryWire } from "@/ui/stores/brush_library";

export interface BrushLibraryRecentlyDeletedProps {
  entries: readonly DeletedEntryWire[];
  onRestore: (entry: DeletedEntryWire) => void;
}

const brushesLabel = (count: number): string => (count === 1 ? "1 brush" : `${count} brushes`);

export const BrushLibraryRecentlyDeleted: FC<BrushLibraryRecentlyDeletedProps> = ({ entries, onRestore }) => {
  if (entries.length === 0) {
    return <div className="flex flex-1 items-center justify-center text-center text-zinc-400 text-xs px-6">Nothing has been deleted</div>;
  }
  return (
    <ul aria-label="Recently deleted" className="studio-scrollbar flex-1 min-h-0 overflow-y-auto overflow-x-hidden px-2 pb-2 flex flex-col gap-1">
      {entries.map((entry) => (
        <li key={entry.name} className="flex items-center gap-2 min-w-0 px-3 py-2 rounded-xl border border-zinc-200/60 dark:border-white/5">
          <div className="flex flex-col min-w-0 flex-1">
            <span className="text-xs font-semibold truncate text-zinc-800 dark:text-zinc-200" title={entry.label}>{entry.label}</span>
            <span className="text-[10px] text-zinc-400 dark:text-zinc-500 truncate">
              {brushesLabel(entry.brushCount)} · deleted {entry.deletedDate}
            </span>
          </div>
          <button
            type="button"
            onClick={() => onRestore(entry)}
            aria-label={`Restore ${entry.label}`}
            title={`Restore ${entry.label}`}
            className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-xs font-medium text-blue-600 dark:text-blue-400 hover:bg-zinc-200/60 dark:hover:bg-zinc-700/60 cursor-pointer shrink-0"
          >
            <RotateCcw className="w-3.5 h-3.5" aria-hidden="true" />
            Restore
          </button>
        </li>
      ))}
    </ul>
  );
};
