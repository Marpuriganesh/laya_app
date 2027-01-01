/**
 * Left rail of brush folders. One folder is selected at a time. While searching the rail is
 * disabled, because the list then shows matches from every folder.
 */

import type { FC } from "react";
import { Brush, Folder, Star } from "lucide-react";
import type { LibraryGroup, LibraryGroupKind } from "@/ui/stores/brush_library_groups";

export interface BrushLibraryRailProps {
  groups: readonly LibraryGroup[];
  selectedId: string | null;
  disabled: boolean;
  onSelect: (groupId: string) => void;
}

const GROUP_ICONS: Record<LibraryGroupKind, typeof Folder> = {
  favourites: Star,
  basic: Brush,
  mine: Folder,
  imported: Folder,
  bundle: Folder,
};

export const BrushLibraryRail: FC<BrushLibraryRailProps> = ({ groups, selectedId, disabled, onSelect }) => (
  <nav aria-label="Brush folders" className="studio-scrollbar w-36 shrink-0 overflow-y-auto overflow-x-hidden border-r border-zinc-200 dark:border-white/5 p-2 flex flex-col gap-0.5">
    {groups.map((group) => {
      const isSelected = !disabled && group.id === selectedId;
      const Icon = GROUP_ICONS[group.kind];
      return (
        <button
          key={group.id}
          type="button"
          onClick={() => onSelect(group.id)}
          disabled={disabled}
          aria-current={isSelected ? "true" : undefined}
          title={disabled ? "Clear the search to browse folders" : group.name}
          className={`flex items-center gap-2 min-w-0 w-full px-2.5 py-2 rounded-lg text-left text-xs font-medium transition-colors cursor-pointer disabled:cursor-default disabled:opacity-60 ${
            isSelected
              ? "bg-zinc-200/80 text-zinc-900 dark:bg-white/10 dark:text-zinc-100"
              : "text-zinc-500 dark:text-zinc-400 hover:bg-zinc-100 dark:hover:bg-white/5"
          }`}
        >
          <Icon className={`w-4 h-4 shrink-0 ${isSelected ? "text-blue-500" : ""}`} aria-hidden="true" />
          <span className="truncate min-w-0">{group.name}</span>
        </button>
      );
    })}
  </nav>
);
