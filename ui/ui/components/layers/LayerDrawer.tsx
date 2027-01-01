import { useEffect, useState, type FC } from "react";
import { ChevronRight } from "lucide-react";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";
import type { LayerItem } from "@/types/layer";
import { PillSlider } from "@/ui/components/PillSlider";
import { percentLabel } from "@/ui/components/pillSliderMath";
import { BlendModeList } from "@/ui/components/layers/BlendModeList";
import { LayerActionButtons } from "@/ui/components/layers/LayerActionButtons";
import { blendModeLabel } from "@/ui/components/layers/layerRowModel";

/** Options drawer under the active non-background layer. */
export const LayerDrawer: FC<{ layer: LayerItem; nonBackgroundCount: number }> = ({ layer, nonBackgroundCount }) => {
  const { setLayerOpacity, setLayerBlendMode, adjustVectorLineWidth } = useDocumentStore();
  const [isBlendOpen, setIsBlendOpen] = useState(false);

  useEffect(() => {
    triggerNativeUiRectsSync();
  }, [isBlendOpen]);

  const pickBlend = (mode: LayerItem["blendMode"]) => {
    setLayerBlendMode(layer.id, mode);
    setIsBlendOpen(false);
  };

  return (
    <div className="mx-4 mb-2 flex flex-col gap-2 rounded-[14px] bg-zinc-100 p-2.5 dark:bg-[#FFFFFF0A]">
      <PillSlider
        label="Opacity"
        value={layer.opacity}
        valueLabel={percentLabel(layer.opacity)}
        onChange={(opacity) => setLayerOpacity(layer.id, opacity)}
      />
      <button
        type="button"
        onClick={() => setIsBlendOpen((open) => !open)}
        aria-expanded={isBlendOpen}
        className="flex h-9 items-center justify-between rounded-[10px] bg-zinc-200 px-3 text-xs font-normal text-zinc-700 dark:bg-[#29292D] dark:text-[#F2F2F3]"
      >
        <span className="text-zinc-500 dark:text-[#8E8E93]">Blend</span>
        <span className="flex items-center gap-1">
          {blendModeLabel(layer.blendMode)}
          <ChevronRight className={`w-4 h-4 text-zinc-500 transition-transform dark:text-[#8E8E93] ${isBlendOpen ? "rotate-90" : ""}`} />
        </span>
      </button>
      {isBlendOpen && <BlendModeList value={layer.blendMode} onPick={pickBlend} />}
      <LayerActionButtons layer={layer} nonBackgroundCount={nonBackgroundCount} />
      {layer.kind === "vector" && (
        <div className="flex items-center justify-end gap-1.5">
          <button
            type="button"
            onClick={() => adjustVectorLineWidth(layer.id, 0.85)}
            aria-label="Make vector lines thinner"
            title="Make vector lines thinner (-15%)"
            className="rounded-lg bg-zinc-200 px-2.5 py-1 text-[11px] font-medium text-zinc-700 dark:bg-[#29292D] dark:text-[#F2F2F3]"
          >
            Thinner
          </button>
          <button
            type="button"
            onClick={() => adjustVectorLineWidth(layer.id, 1.15)}
            aria-label="Make vector lines thicker"
            title="Make vector lines thicker (+15%)"
            className="rounded-lg bg-zinc-200 px-2.5 py-1 text-[11px] font-medium text-zinc-700 dark:bg-[#29292D] dark:text-[#F2F2F3]"
          >
            Thicker
          </button>
        </div>
      )}
    </div>
  );
};
