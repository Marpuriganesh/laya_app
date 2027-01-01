import { useRef, useState, type FC, type KeyboardEvent } from "react";

export interface LayerNameFieldProps {
  name: string;
  muted?: boolean;
  /** When false (background), the name is shown read-only. */
  editable?: boolean;
  onRename: (name: string) => void;
}

/** Double-click the name to rename. Enter saves, Escape cancels, blur saves. */
export const LayerNameField: FC<LayerNameFieldProps> = ({ name, muted = false, editable = true, onRename }) => {
  const [isEditing, setIsEditing] = useState(false);
  const [draft, setDraft] = useState(name);
  // Guards against a second finish call (e.g. Escape unmounts the input, which may blur it).
  const finishedRef = useRef(false);

  const startEditing = () => {
    finishedRef.current = false;
    setDraft(name);
    setIsEditing(true);
  };

  const finish = (save: boolean) => {
    if (finishedRef.current) return;
    finishedRef.current = true;
    const next = draft.trim();
    if (save && next && next !== name) onRename(next);
    setIsEditing(false);
  };

  const handleKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    e.stopPropagation();
    if (e.key === "Enter") finish(true);
    if (e.key === "Escape") finish(false);
  };

  if (isEditing) {
    return (
      <input
        autoFocus
        aria-label="Layer name"
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={handleKeyDown}
        onBlur={() => finish(true)}
        onClick={(e) => e.stopPropagation()}
        className="min-w-0 w-full rounded bg-white px-1 text-[13px] font-medium text-zinc-900 outline-none ring-1 ring-blue-500 dark:bg-[#1C1C1E] dark:text-[#F2F2F3]"
      />
    );
  }

  return (
    <span
      onDoubleClick={editable ? startEditing : undefined}
      title={editable ? "Double-click to rename" : undefined}
      className={`min-w-0 truncate text-[13px] font-medium ${
        muted ? "text-zinc-500 dark:text-[#8E8E93]" : "text-zinc-900 dark:text-[#F2F2F3]"
      }`}
    >
      {name}
    </span>
  );
};
