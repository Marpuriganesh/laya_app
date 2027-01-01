/** Search field shown under the header when search is open. Escape clears the text and closes the search. */

import type { FC, KeyboardEvent } from "react";
import { X } from "lucide-react";

export interface BrushLibrarySearchFieldProps {
  query: string;
  onQueryChange: (query: string) => void;
  onClose: () => void;
}

export const BrushLibrarySearchField: FC<BrushLibrarySearchFieldProps> = ({ query, onQueryChange, onClose }) => {
  const handleKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    }
  };

  return (
    <div className="relative flex items-center px-3 pt-3 pb-2 shrink-0">
      <input
        type="text"
        autoFocus
        value={query}
        onChange={(e) => onQueryChange(e.target.value)}
        onKeyDown={handleKeyDown}
        placeholder="Search brushes"
        aria-label="Search brushes"
        className="w-full min-w-0 pl-3 pr-8 py-1.5 rounded-lg text-xs text-zinc-800 dark:text-zinc-100 bg-white dark:bg-zinc-800/60 border border-zinc-200 dark:border-white/5 placeholder:text-zinc-400 outline-none focus-visible:ring-2 focus-visible:ring-blue-500/60"
      />
      <button
        type="button"
        onClick={onClose}
        aria-label="Close search"
        title="Close search"
        className="absolute right-5 p-1 rounded-md text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200 cursor-pointer"
      >
        <X className="w-3.5 h-3.5" />
      </button>
    </div>
  );
};
