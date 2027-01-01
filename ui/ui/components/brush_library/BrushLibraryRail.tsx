/**
 * Left rail of brush folders, 170px wide. Top-level folders have chevrons; user folders hold one level of subfolders.
 * A user folder's "+" (on hover) adds a subfolder. The footer has "Recently deleted" (only when something is in it) and
 * "+ New folder". Name entry is inline: Enter saves, Escape cancels. Right click (or the "..." button) opens the folder menu.
 * While searching the rail is disabled, because the list then shows matches from every folder.
 */

import { useEffect, useRef, useState, type FC, type KeyboardEvent, type PointerEvent } from "react";
import { Brush, ChevronDown, ChevronRight, Folder, MoreHorizontal, Plus, Star, Tag, Trash2 } from "lucide-react";
import type { LibraryGroup, LibraryGroupKind, RailRow } from "@/ui/stores/brush_library_groups";
import { validateFolderName } from "@/ui/stores/brush_library_groups";
import { FOLDER_DROP_ATTRIBUTE } from "@/ui/components/brush_library/brush_drag";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";

/** The rail entry for deleted folders. Not a real folder id. */
export const RECENTLY_DELETED_ID = "recently-deleted";

const GROUP_ICONS: Record<LibraryGroupKind, typeof Folder> = {
  favourites: Star,
  basic: Brush,
  mine: Folder,
  imported: Folder,
  bundle: Folder,
  user: Folder,
  bundleTag: Tag,
};

/** The inline name field: a new folder (top level or under `parentId`) or a rename of `folderId`. */
export type FolderEdit = { mode: "new"; parentId: string | null } | { mode: "rename"; folderId: string };

/** A pen or touch press this long opens the folder menu (touch and pen have no right click). */
const PRESS_HOLD_MS = 500;
/** A press that moves farther than this is a drag or a scroll, not a long press. */
const PRESS_SLOP_PX = 8;

interface PendingPress {
  timer: number;
  x: number;
  y: number;
}

interface FolderMenu {
  group: LibraryGroup;
  x: number;
  y: number;
}

export interface BrushLibraryRailProps {
  rows: readonly RailRow[];
  collapsed: readonly string[];
  selectedId: string | null;
  disabled: boolean;
  /** The folder a brush is dragged over, for the highlight. */
  dragOverFolderId: string | null;
  deletedCount: number;
  onSelect: (id: string) => void;
  onToggleCollapsed: (id: string, collapsed: boolean) => void;
  onCreateFolder: (name: string, parentId: string | null) => Promise<unknown>;
  onRenameFolder: (folderId: string, name: string) => Promise<unknown>;
  onRequestDelete: (group: LibraryGroup) => void;
}

const rowClass = (isSelected: boolean) =>
  `flex items-center gap-1.5 min-w-0 w-full px-2 py-1.5 rounded-lg text-left text-xs font-medium transition-colors cursor-pointer disabled:cursor-default disabled:opacity-60 ${
    isSelected ? "bg-zinc-200/80 text-zinc-900 dark:bg-white/10 dark:text-zinc-100" : "text-zinc-500 dark:text-zinc-400 hover:bg-zinc-100 dark:hover:bg-white/5"
  }`;

export const BrushLibraryRail: FC<BrushLibraryRailProps> = ({
  rows,
  collapsed,
  selectedId,
  disabled,
  dragOverFolderId,
  deletedCount,
  onSelect,
  onToggleCollapsed,
  onCreateFolder,
  onRenameFolder,
  onRequestDelete,
}) => {
  const [edit, setEdit] = useState<FolderEdit | null>(null);
  const [draft, setDraft] = useState("");
  const [nameError, setNameError] = useState<string | null>(null);
  const [menu, setMenu] = useState<FolderMenu | null>(null);
  const pressRef = useRef<PendingPress | null>(null);

  // Keep the native overlay's hit rects in step with the menu.
  useEffect(() => {
    triggerNativeUiRectsSync();
  }, [menu, edit]);

  // The menu closes on Escape or on a press anywhere else.
  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") close();
    };
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [menu]);

  const startEdit = (next: FolderEdit, initialName: string) => {
    setMenu(null);
    setEdit(next);
    setDraft(initialName);
    setNameError(null);
  };

  const cancelEdit = () => {
    setEdit(null);
    setNameError(null);
  };

  const commitEdit = async () => {
    if (!edit) return;
    const checked = validateFolderName(draft);
    if (!checked.ok) {
      setNameError(checked.error);
      return;
    }
    try {
      if (edit.mode === "new") await onCreateFolder(checked.name, edit.parentId);
      else await onRenameFolder(edit.folderId, checked.name);
      cancelEdit();
    } catch {
      // The library store keeps the message; the notes show it. The field stays open to retry.
    }
  };

  const handleEditKey = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter") {
      event.preventDefault();
      void commitEdit();
    } else if (event.key === "Escape") {
      event.preventDefault();
      cancelEdit();
    }
  };

  const nameField = (initial: string) => (
    <div className="flex flex-col gap-0.5 min-w-0 w-full">
      <input
        autoFocus
        aria-label="Folder name"
        aria-invalid={nameError !== null}
        value={draft}
        onChange={(event) => {
          setDraft(event.target.value);
          setNameError(null);
        }}
        onKeyDown={handleEditKey}
        onBlur={cancelEdit}
        placeholder={initial}
        className="w-full min-w-0 px-2 py-1 rounded-md text-xs bg-white dark:bg-zinc-800 border border-blue-500 outline-none text-zinc-900 dark:text-zinc-100"
      />
      {nameError && <span className="text-[10px] text-red-600 dark:text-red-400 break-words">{nameError}</span>}
    </div>
  );

  const openMenu = (group: LibraryGroup, x: number, y: number) => {
    if (group.kind !== "user" && group.kind !== "bundle") return;
    setMenu({ group, x, y });
  };

  const cancelPress = () => {
    if (!pressRef.current) return;
    window.clearTimeout(pressRef.current.timer);
    pressRef.current = null;
  };

  // A pen or touch press held still opens the menu. Mouse users have the right click and the "..." button.
  const startPress = (event: PointerEvent<HTMLDivElement>, group: LibraryGroup) => {
    if (event.pointerType === "mouse" || (group.kind !== "user" && group.kind !== "bundle")) return;
    cancelPress();
    const { clientX: x, clientY: y } = event;
    const timer = window.setTimeout(() => {
      pressRef.current = null;
      openMenu(group, x, y);
    }, PRESS_HOLD_MS);
    pressRef.current = { timer, x, y };
  };

  const moveWhilePressed = (event: PointerEvent<HTMLDivElement>) => {
    const press = pressRef.current;
    if (press && Math.hypot(event.clientX - press.x, event.clientY - press.y) > PRESS_SLOP_PX) cancelPress();
  };

  useEffect(() => cancelPress, []);

  const renderRow = ({ group, depth }: RailRow) => {
    const isSelected = !disabled && group.id === selectedId;
    const Icon = GROUP_ICONS[group.kind];
    const isUser = group.kind === "user";
    const canAddSubfolder = isUser && depth === 0;
    const hasMenu = group.kind === "user" || group.kind === "bundle";
    const isOpen = !collapsed.includes(group.id);
    const isDropTarget = isUser && dragOverFolderId === group.id;
    const isRenaming = edit?.mode === "rename" && edit.folderId === group.id;
    const canCollapse = depth === 0 && group.kind !== "favourites";

    return (
      <div key={group.id} className="flex flex-col gap-0.5" {...(isUser ? { [FOLDER_DROP_ATTRIBUTE]: group.id } : {})}>
        <div
          onContextMenu={(event) => {
            if (!hasMenu) return;
            event.preventDefault();
            cancelPress();
            openMenu(group, event.clientX, event.clientY);
          }}
          onPointerDown={(event) => startPress(event, group)}
          onPointerMove={moveWhilePressed}
          onPointerUp={cancelPress}
          onPointerCancel={cancelPress}
          className={`group relative flex items-center min-w-0 rounded-lg ${depth === 1 ? "pl-5" : ""} ${isDropTarget ? "ring-2 ring-blue-500 bg-blue-500/10" : ""}`}
        >
          {canCollapse ? (
            <button
              type="button"
              onClick={() => onToggleCollapsed(group.id, isOpen)}
              aria-label={isOpen ? `Collapse ${group.name}` : `Expand ${group.name}`}
              aria-expanded={isOpen}
              className="p-0.5 text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200 cursor-pointer shrink-0"
            >
              {isOpen ? <ChevronDown className="w-3 h-3" aria-hidden="true" /> : <ChevronRight className="w-3 h-3" aria-hidden="true" />}
            </button>
          ) : (
            <span className="w-4 shrink-0" aria-hidden="true" />
          )}
          {isRenaming ? (
            nameField(group.name)
          ) : (
            <button
              type="button"
              onClick={() => onSelect(group.id)}
              disabled={disabled}
              aria-current={isSelected ? "true" : undefined}
              title={disabled ? "Clear the search to browse folders" : group.name}
              className={rowClass(isSelected)}
            >
              <Icon className={`w-4 h-4 shrink-0 ${isSelected ? "text-blue-500" : ""}`} aria-hidden="true" />
              <span className="truncate min-w-0">{group.name}</span>
            </button>
          )}
          {!isRenaming && canAddSubfolder && (
            <button
              type="button"
              onClick={() => startEdit({ mode: "new", parentId: group.id }, "New subfolder")}
              aria-label={`New subfolder in ${group.name}`}
              title="New subfolder"
              className="absolute right-6 top-1/2 -translate-y-1/2 p-0.5 rounded text-zinc-400 hover:text-blue-600 opacity-0 group-hover:opacity-100 focus-visible:opacity-100 cursor-pointer"
            >
              <Plus className="w-3.5 h-3.5" aria-hidden="true" />
            </button>
          )}
          {!isRenaming && hasMenu && (
            <button
              type="button"
              onClick={(event) => openMenu(group, event.clientX, event.clientY)}
              aria-label={`Folder actions for ${group.name}`}
              aria-haspopup="menu"
              title="Folder actions"
              className="absolute right-0.5 top-1/2 -translate-y-1/2 p-0.5 rounded bg-white/80 dark:bg-zinc-900/80 text-zinc-500 hover:text-zinc-800 dark:hover:text-zinc-100 cursor-pointer"
            >
              <MoreHorizontal className="w-3.5 h-3.5" aria-hidden="true" />
            </button>
          )}
        </div>
        {edit?.mode === "new" && edit.parentId === group.id && isOpen && (
          <div className="pl-5">{nameField("New subfolder")}</div>
        )}
      </div>
    );
  };

  const topLevelNew = edit?.mode === "new" && edit.parentId === null;

  return (
    <nav
      aria-label="Brush folders"
      onPointerDown={(event) => event.stopPropagation()}
      className="studio-scrollbar w-[170px] shrink-0 overflow-y-auto overflow-x-hidden border-r border-zinc-200 dark:border-white/5 p-2 flex flex-col gap-0.5"
    >
      <div className="flex-1 flex flex-col gap-0.5 min-h-0">
        {rows.map(renderRow)}
        {topLevelNew && <div>{nameField("New folder")}</div>}
      </div>

      <div className="shrink-0 mt-2 pt-2 border-t border-zinc-200 dark:border-white/5 flex flex-col gap-0.5">
        {deletedCount > 0 && (
          <button type="button" onClick={() => onSelect(RECENTLY_DELETED_ID)} disabled={disabled} aria-current={!disabled && selectedId === RECENTLY_DELETED_ID ? "true" : undefined} className={rowClass(!disabled && selectedId === RECENTLY_DELETED_ID)}>
            <Trash2 className="w-4 h-4 shrink-0" aria-hidden="true" />
            <span className="truncate min-w-0">Recently deleted</span>
          </button>
        )}
        <button
          type="button"
          onClick={() => startEdit({ mode: "new", parentId: null }, "New folder")}
          disabled={disabled}
          className="flex items-center gap-1.5 w-full px-2 py-1.5 rounded-lg text-left text-xs font-medium text-zinc-500 dark:text-zinc-400 hover:bg-zinc-100 dark:hover:bg-white/5 cursor-pointer disabled:cursor-default"
        >
          <Plus className="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
          <span>New folder</span>
        </button>
      </div>

      {menu && (
        <div
          role="menu"
          data-native-ui="brush-folder-menu"
          aria-label={`Actions for ${menu.group.name}`}
          onPointerDown={(event) => event.stopPropagation()}
          style={{ left: menu.x, top: menu.y }}
          className="fixed z-50 min-w-36 overflow-hidden rounded-lg border border-zinc-200 dark:border-white/10 bg-white dark:bg-zinc-800 py-1 text-xs shadow-lg"
        >
          {menu.group.kind === "user" && menu.group.parentId === null && (
            <button type="button" role="menuitem" onClick={() => startEdit({ mode: "new", parentId: menu.group.id }, "New subfolder")} className="block w-full px-3 py-1.5 text-left text-zinc-700 dark:text-zinc-200 hover:bg-zinc-100 dark:hover:bg-white/10 cursor-pointer">
              New subfolder
            </button>
          )}
          {menu.group.kind === "user" && (
            <button type="button" role="menuitem" onClick={() => startEdit({ mode: "rename", folderId: menu.group.id }, menu.group.name)} className="block w-full px-3 py-1.5 text-left text-zinc-700 dark:text-zinc-200 hover:bg-zinc-100 dark:hover:bg-white/10 cursor-pointer">
              Rename
            </button>
          )}
          <div className="my-1 border-t border-zinc-200 dark:border-white/10" />
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              const group = menu.group;
              setMenu(null);
              onRequestDelete(group);
            }}
            className="block w-full px-3 py-1.5 text-left text-red-600 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-950/30 cursor-pointer"
          >
            Delete
          </button>
        </div>
      )}
    </nav>
  );
};
