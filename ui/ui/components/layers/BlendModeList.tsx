import type { FC } from "react";
import type { LayerBlendMode } from "@/types/layer";
import { BLEND_MODE_OPTIONS } from "@/ui/components/layers/layerRowModel";

export interface BlendModeListProps {
  value: LayerBlendMode;
  onPick: (mode: LayerBlendMode) => void;
}

/** Full list of blend modes, shown under the drawer's Blend row. */
export const BlendModeList: FC<BlendModeListProps> = ({ value, onPick }) => (
  <div role="menu" aria-label="Blend mode" className="flex max-h-56 flex-col overflow-y-auto rounded-xl bg-zinc-100 p-1 dark:bg-[#29292D]">
    {BLEND_MODE_OPTIONS.map((option) => {
      const selected = option.value === value;
      return (
        <button
          key={option.value}
          type="button"
          role="menuitemradio"
          aria-checked={selected}
          onClick={() => onPick(option.value)}
          className={`flex items-center justify-between rounded-lg px-2.5 py-1.5 text-left text-xs font-medium transition-colors ${
            selected
              ? "bg-blue-500/20 text-blue-700 dark:text-[#3B82F6]"
              : "text-zinc-700 hover:bg-zinc-200 dark:text-[#F2F2F3] dark:hover:bg-white/10"
          }`}
        >
          <span>{option.label}</span>
          <span className="text-[11px] text-zinc-500 dark:text-[#8E8E93]">{option.code}</span>
        </button>
      );
    })}
  </div>
);
