/**
 * Remove-bundle controls for the selected bundle folder. The trash button toggles a confirmation;
 * confirming moves the bundle's brushes to the .deleted folder through `onRemove`.
 */

import type { FC } from "react";
import { Trash2 } from "lucide-react";

export interface BrushLibraryRemoveButtonProps {
  folderName: string;
  onToggle: () => void;
}

export const BrushLibraryRemoveButton: FC<BrushLibraryRemoveButtonProps> = ({ folderName, onToggle }) => (
  <button
    type="button"
    onClick={onToggle}
    title={`Remove the ${folderName} bundle`}
    aria-label={`Remove the ${folderName} bundle`}
    className="p-1.5 rounded-lg text-zinc-400 hover:text-red-600 hover:bg-zinc-200/60 dark:hover:text-red-400 dark:hover:bg-zinc-700/60 transition-colors cursor-pointer shrink-0"
  >
    <Trash2 className="w-4 h-4" />
  </button>
);

export interface BrushLibraryRemoveConfirmProps {
  folderName: string;
  brushCount: number;
  onCancel: () => void;
  onRemove: () => void;
}

export const BrushLibraryRemoveConfirm: FC<BrushLibraryRemoveConfirmProps> = ({ folderName, brushCount, onCancel, onRemove }) => (
  <div role="group" aria-label={`Confirm removing ${folderName}`} className="mx-3 mb-2 shrink-0 flex flex-col gap-2 rounded-lg border border-red-200 dark:border-red-900/60 bg-red-50 dark:bg-red-950/30 p-2.5 text-[11px] text-zinc-700 dark:text-zinc-200">
    <p className="break-words min-w-0">
      Remove the <span className="font-semibold">{folderName}</span> bundle? Its {brushCount} brushes move to the .deleted folder.
    </p>
    <div className="flex gap-2 justify-end">
      <button type="button" onClick={onCancel} className="px-3 py-1.5 rounded-md text-xs font-medium text-zinc-600 dark:text-zinc-300 hover:bg-zinc-200/60 dark:hover:bg-zinc-700/60 cursor-pointer">
        Cancel
      </button>
      <button type="button" onClick={onRemove} className="px-3 py-1.5 rounded-md text-xs font-semibold text-white bg-red-600 hover:bg-red-700 cursor-pointer">
        Remove bundle
      </button>
    </div>
  </div>
);
