import { useState, type ChangeEvent, type FC } from "react";
import { sliderFraction } from "@/ui/components/pillSliderMath";

export interface PillSliderProps {
  label: string;
  value: number;
  min?: number;
  max?: number;
  step?: number;
  /** Text shown inside the pill on the right, and in the drag bubble. */
  valueLabel: string;
  onChange: (value: number) => void;
  disabled?: boolean;
}

/**
 * 36px pill slider: the fill is the track, label inside left, value inside right.
 * A transparent native range input sits on top, so keyboard and screen readers work.
 */
export const PillSlider: FC<PillSliderProps> = ({
  label,
  value,
  min = 0,
  max = 1,
  step = 0.01,
  valueLabel,
  onChange,
  disabled = false,
}) => {
  const [isDragging, setIsDragging] = useState(false);
  const fillPercent = `${sliderFraction(value, min, max) * 100}%`;

  return (
    <div
      className={`relative w-full ${disabled ? "opacity-40" : ""}`}
      onPointerDown={(e) => e.stopPropagation()}
    >
      {isDragging && (
        <div
          aria-hidden="true"
          className="pointer-events-none absolute -top-8 z-10 -translate-x-1/2 rounded-md bg-zinc-900 px-2 py-0.5 text-xs font-semibold text-white dark:bg-[#F2F2F3] dark:text-[#1C1C1E]"
          style={{ left: fillPercent }}
        >
          {valueLabel}
        </div>
      )}
      <div className="relative h-9 w-full overflow-hidden rounded-[10px] bg-zinc-200 dark:bg-[#29292D] has-[:focus-visible]:ring-2 has-[:focus-visible]:ring-blue-500">
        <div
          aria-hidden="true"
          className="absolute inset-y-0 left-0 bg-blue-500/30 dark:bg-[#3B82F6]/35"
          style={{ width: fillPercent }}
        />
        <div
          aria-hidden="true"
          className="absolute top-[9px] h-[18px] w-[3px] rounded-full bg-zinc-900 dark:bg-[#F2F2F3]"
          // Sits 6px inside the fill end; clamped so it never leaves the pill at 0% or 100%.
          style={{ left: `max(0px, calc(${fillPercent} - 6px))` }}
        />
        <span className="pointer-events-none absolute inset-y-0 left-3 flex items-center text-xs font-medium text-zinc-700 dark:text-[#F2F2F3]">
          {label}
        </span>
        <span className="pointer-events-none absolute inset-y-0 right-3 flex items-center text-xs font-medium text-zinc-700 dark:text-[#F2F2F3]">
          {valueLabel}
        </span>
        <input
          type="range"
          aria-label={label}
          aria-valuetext={valueLabel}
          min={min}
          max={max}
          step={step}
          value={value}
          disabled={disabled}
          onChange={(e: ChangeEvent<HTMLInputElement>) => onChange(parseFloat(e.target.value))}
          onPointerDown={() => setIsDragging(true)}
          onPointerUp={() => setIsDragging(false)}
          onPointerCancel={() => setIsDragging(false)}
          onBlur={() => setIsDragging(false)}
          className="absolute inset-0 h-full w-full cursor-pointer opacity-0 disabled:cursor-not-allowed"
        />
      </div>
    </div>
  );
};
