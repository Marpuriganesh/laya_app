import type { FC } from "react";
import { Layers } from "lucide-react";
import { FloatingWindowPanel } from "@/ui/components/FloatingWindowPanel";
import { LayersPanelContent } from "@/ui/components/LayersPanelContent";
import { AddLayerMenu } from "@/ui/components/layers/AddLayerMenu";

interface LayersPopoverProps {
  isOpen: boolean;
  onClose: () => void;
}

export const LayersPopover: FC<LayersPopoverProps> = ({
  isOpen,
  onClose,
}) => {
  return (
    <FloatingWindowPanel
      title="Layers"
      icon={<Layers className="w-4 h-4 text-zinc-300" />}
      isOpen={isOpen}
      onClose={onClose}
      width={300}
      height={440}
      headerActions={<AddLayerMenu />}
      anchorClassName="fixed right-4 top-16"
    >
      <LayersPanelContent />
    </FloatingWindowPanel>
  );
};
