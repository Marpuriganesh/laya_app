/**
 * Confirmation before a folder is deleted. Deleting only moves it to "Recently deleted", where it can be restored,
 * so the text says that and nothing more.
 */

import type { FC } from "react";

export interface BrushLibraryDeleteConfirmProps {
  folderName: string;
  /** Brushes in the folder and its subfolders. */
  brushCount: number;
  onCancel: () => void;
  onDelete: () => void;
}

export const BrushLibraryDeleteConfirm: FC<BrushLibraryDeleteConfirmProps> = ({ folderName, brushCount, onCancel, onDelete }) => {
  const brushes = brushCount === 1 ? "1 brush" : `${brushCount} brushes`;
  return (
    <div role="alertdialog" aria-label={`Delete ${folderName}`} data-native-ui="brush-folder-delete" onPointerDown={(event) => event.stopPropagation()} className="mx-3 mb-2 shrink-0 flex flex-col gap-2 overflow-hidden rounded-lg border border-red-200 dark:border-red-900/60 bg-red-50 dark:bg-red-950/30 p-2.5 text-[11px] text-zinc-700 dark:text-zinc-200">
      <p className="break-words min-w-0">
        Delete <span className="font-semibold">{folderName}</span> and its {brushes}? They move to Recently deleted, where you can restore them.
      </p>
      <div className="flex gap-2 justify-end">
        <button type="button" onClick={onCancel} className="px-3 py-1.5 rounded-md text-xs font-medium text-zinc-600 dark:text-zinc-300 hover:bg-zinc-200/60 dark:hover:bg-zinc-700/60 cursor-pointer">
          Cancel
        </button>
        <button type="button" onClick={onDelete} className="px-3 py-1.5 rounded-md text-xs font-semibold text-white bg-red-600 hover:bg-red-700 cursor-pointer">
          Delete folder
        </button>
      </div>
    </div>
  );
};
