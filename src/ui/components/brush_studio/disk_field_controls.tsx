// Form controls shared by the disk (.kpp) Studio pages. They only show values and report edits; the callers send
// them to Rust.
import { useEffect, useState, type FC, type ReactNode } from "react";
import { parseTextureNumber } from "@/engine/brush/disk_texture";

/** Input box class of the disk pages. */
export const INPUT_CLASS =
  "w-24 max-w-full rounded border border-zinc-300 dark:border-zinc-700 bg-transparent px-1.5 py-0.5 font-mono disabled:opacity-40";

interface NumberFieldProps {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  suffix?: string;
  /** A disabled box shows its value and takes no edit. */
  disabled?: boolean;
  onCommit: (value: number) => void;
}

/** A number box that commits on blur or Enter. Typing "0.5" passes through "0", so it must not commit each keystroke. */
export const NumberField: FC<NumberFieldProps> = ({ label, value, min, max, step, suffix, disabled = false, onCommit }) => {
  const [text, setText] = useState(String(value));
  useEffect(() => setText(String(value)), [value]);

  const commit = () => {
    const parsed = parseTextureNumber(text);
    if (parsed === null) {
      setText(String(value));
      return;
    }
    const clamped = Math.min(max, Math.max(min, parsed));
    setText(String(clamped));
    if (clamped !== value) onCommit(clamped);
  };

  return (
    <label className="flex items-center justify-between gap-2 text-xs">
      <span className="font-medium text-zinc-700 dark:text-zinc-300">{label}</span>
      <span className="flex items-center gap-1">
        <input
          type="number"
          aria-label={label}
          min={min}
          max={max}
          step={step}
          value={text}
          disabled={disabled}
          onChange={(event) => setText(event.target.value)}
          onBlur={commit}
          onKeyDown={(event) => {
            if (event.key === "Enter") commit();
          }}
          className={INPUT_CLASS}
        />
        {suffix && <span className="text-zinc-500 dark:text-zinc-400">{suffix}</span>}
      </span>
    </label>
  );
};

export const CheckField: FC<{ label: string; checked: boolean; onChange: (value: boolean) => void }> = ({ label, checked, onChange }) => (
  <label className="flex items-center justify-between gap-2 text-xs">
    <span className="font-medium text-zinc-700 dark:text-zinc-300">{label}</span>
    <input
      type="checkbox"
      aria-label={label}
      checked={checked}
      onChange={(event) => onChange(event.target.checked)}
      className="accent-blue-600"
    />
  </label>
);

export const Section: FC<{ title: string; children: ReactNode }> = ({ title, children }) => (
  <section className="flex flex-col gap-3 rounded-xl border border-zinc-200 dark:border-white/5 p-4">
    <h4 className="text-xs font-bold uppercase tracking-wide text-zinc-500 dark:text-zinc-400">{title}</h4>
    {children}
  </section>
);
