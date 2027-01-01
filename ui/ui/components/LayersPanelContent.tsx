import { useEffect, useState, type FC } from "react";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";
import { LayerRow } from "@/ui/components/layers/LayerRow";
import { LayerDrawer } from "@/ui/components/layers/LayerDrawer";
import { countNonBackgroundLayers } from "@/ui/components/layers/layerRowModel";
import { useLayerThumbnails } from "@/ui/hooks/useLayerThumbnails";

/** Layers list. Clicking the active row toggles its options drawer. */
export const LayersPanelContent: FC = () => {
  const { layerStack, setActiveLayerId } = useDocumentStore();
  const [drawerLayerId, setDrawerLayerId] = useState<string | null>(null);
  const activeLayerId = layerStack.activeLayerId;
  const nonBackgroundCount = countNonBackgroundLayers(layerStack.layers);
  const thumbnails = useLayerThumbnails(layerStack.layers);

  useEffect(() => {
    triggerNativeUiRectsSync();
  }, [drawerLayerId]);

  const handleRowClick = (layerId: string) => {
    if (layerId !== activeLayerId) {
      setActiveLayerId(layerId);
      setDrawerLayerId(null);
      return;
    }
    setDrawerLayerId((openId) => (openId === layerId ? null : layerId));
  };

  return (
    <div
      className="flex h-full flex-col bg-zinc-50 text-zinc-900 dark:bg-[#1C1C1E] dark:text-[#F2F2F3] select-none"
      onPointerDown={(e) => e.stopPropagation()}
    >
      <div className="flex-1 min-h-0 overflow-y-auto px-2 py-2 flex flex-col gap-0.5">
        {layerStack.layers.map((layer) => {
          const isActive = layer.id === activeLayerId;
          const isDrawerOpen = isActive && drawerLayerId === layer.id;
          return (
            <div key={layer.id} className="flex flex-col">
              <LayerRow
                layer={layer}
                thumbnail={thumbnails.pixels[layer.id]}
                maskThumbnail={thumbnails.masks[layer.id]}
                isActive={isActive}
                isDrawerOpen={isDrawerOpen}
                onRowClick={() => handleRowClick(layer.id)}
              />
              {layer.isBackground && <div aria-hidden="true" className="mx-4 my-1 h-px bg-zinc-200 dark:bg-white/10" />}
              {isDrawerOpen && !layer.isBackground && (
                <LayerDrawer layer={layer} nonBackgroundCount={nonBackgroundCount} />
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
};
