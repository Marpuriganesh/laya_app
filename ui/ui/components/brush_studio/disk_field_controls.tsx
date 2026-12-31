// Form controls shared by the disk (.kpp) Studio pages. They only show values and report edits; the callers send
// them to Rust.
import { useEffect, useRef, useState, type FC, type ReactNode } from "react";
import { parseTextureNumber } from "@/engine/brush/disk_texture";

/** Steps the drag slider runs in. Each step is one `rust_studio_set` change at most, after coalescing. */
const SLIDER_STEPS = 1000;

/** Decimal places of a step such as 0.01 (2) or 1 (0). */
export function decimalPlaces(step: number): number {
  const text = String(step);
  const dot = text.indexOf(".");
  return dot < 0 ? 0 : text.length - dot - 1;
}

/** `value` rounded to `places` decimals. */
export function roundTo(value: number, places: number): number {
  const factor = 10 ** places;
  return Math.round(value * factor) / factor;
}

/**
 * Slider position (0 to SLIDER_STEPS) of `value` in `[min, max]`. Logarithmic sliders give small values room:
 * sizes and scales run over decades, so a linear slider would put 1 px at the very left.
 */
export function sliderPosition(value: number, [min, max]: readonly [number, number], logarithmic: boolean): number {
  const clamped = Math.min(max, Math.max(min, value));
  const fraction = logarithmic ? Math.log(clamped / min) / Math.log(max / min) : (clamped - min) / (max - min);
  return Math.round(fraction * SLIDER_STEPS);
}

/** The value at slider position `position`, the inverse of `sliderPosition`. */
export function sliderValue(position: number, [min, max]: readonly [number, number], logarithmic: boolean): number {
  const fraction = Math.min(1, Math.max(0, position / SLIDER_STEPS));
  return logarithmic ? min * (max / min) ** fraction : min + fraction * (max - min);
}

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

interface SliderFieldProps {
  label: string;
  value: number;
  min: number;
  max: number;
  /** Step of the number box, in the value's units (0.01 for a fraction). */
  step: number;
  suffix?: string;
  disabled?: boolean;
  /** Sizes and scales: the slider runs on a log scale. */
  logarithmic?: boolean;
  /** Shows the value times 100 with a % suffix (opacity, flow and the other fractions). The value itself stays a fraction. */
  percent?: boolean;
  /** Decimal places the value is rounded to before it is sent. Defaults to the step's decimals. */
  decimals?: number;
  /** Called on every slider move and on each committed number. The disk queue keeps only the newest value per field. */
  onCommit: (value: number) => void;
}

/**
 * A drag slider with the editable number beside it, the way Studio sliders are laid out. While the pointer is down
 * the slider keeps its own value, so a snapshot that arrives mid-drag does not pull the handle back.
 */
export const SliderField: FC<SliderFieldProps> = ({
  label,
  value,
  min,
  max,
  step,
  suffix,
  disabled = false,
  logarithmic = false,
  percent = false,
  decimals,
  onCommit,
}) => {
  const unit = percent ? 100 : 1;
  const places = decimals ?? decimalPlaces(percent ? step * 100 : step);
  const range: [number, number] = [min, max];
  const [shown, setShown] = useState(value * unit);
  const [text, setText] = useState(String(roundTo(value * unit, places)));
  const dragging = useRef(false);

  useEffect(() => {
    if (!dragging.current) setShown(value * unit);
  }, [value, unit]);
  useEffect(() => setText(String(roundTo(shown, places))), [shown, places]);

  /** Shows `displayed` and sends the value it stands for, clamped into the range. */
  const send = (displayed: number) => {
    const clamped = Math.min(max, Math.max(min, roundTo(displayed / unit, places + (percent ? 2 : 0))));
    setShown(clamped * unit);
    onCommit(clamped);
  };

  // A box that is blurred unchanged sends nothing: each send is a Rust round trip and a new snapshot.
  const commitText = () => {
    const parsed = parseTextureNumber(text);
    if (parsed === null) {
      setText(String(roundTo(shown, places)));
      return;
    }
    const clamped = Math.min(max, Math.max(min, roundTo(parsed / unit, places + (percent ? 2 : 0))));
    if (clamped === value) {
      setShown(clamped * unit);
      return;
    }
    send(parsed);
  };

  return (
    <div className="flex items-center justify-between gap-2 text-xs w-full max-w-full">
      <span className="font-medium text-zinc-700 dark:text-zinc-300 shrink-0">{label}</span>
      <span className="flex items-center gap-2 min-w-0 flex-1 justify-end">
        <input
          type="range"
          aria-label={`${label} slider`}
          min={min}
          max={max}
          step="any"
          value={sliderPosition(shown / unit, range, logarithmic)}
          disabled={disabled}
          onChange={(event) => send(sliderValue(Number(event.target.value), range, logarithmic) * unit)}
          onPointerDown={() => {
            dragging.current = true;
          }}
          onPointerUp={() => {
            dragging.current = false;
          }}
          onPointerCancel={() => {
            dragging.current = false;
          }}
          className="flex-1 min-w-0 accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer disabled:cursor-default disabled:opacity-40"
        />
        <input
          type="number"
          aria-label={label}
          min={min * unit}
          max={max * unit}
          step={percent ? step * 100 : step}
          value={text}
          disabled={disabled}
          onChange={(event) => setText(event.target.value)}
          onBlur={commitText}
          onKeyDown={(event) => {
            if (event.key === "Enter") commitText();
          }}
          className={INPUT_CLASS.replace("w-24", "w-16")}
        />
        {(percent || suffix) && <span className="text-zinc-500 dark:text-zinc-400 shrink-0">{percent ? "%" : suffix}</span>}
      </span>
    </div>
  );
};

