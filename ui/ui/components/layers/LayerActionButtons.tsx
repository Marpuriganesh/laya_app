import type { FC, ReactNode } from "react";
import { CircleDot, Copy, CornerDownRight, Grid3x3, Lock, LockOpen, Trash2 } from "lucide-react";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import type { LayerItem } from "@/types/layer";
import { canDeleteLayer } from "@/ui/components/layers/layerRowModel";

interface ActionButtonProps {
  label: string;
  icon: ReactNode;
  onClick: () => void;
  active?: boolean;
  danger?: boolean;
  disabled?: boolean;
}

const ActionButton: FC<ActionButtonProps> = ({ label, icon, onClick, active = false, danger = false, disabled = false }) => {
  const tone = danger
    ? "text-red-500 dark:text-[#FF6961]"
    : active
      ? "bg-blue-500/20 text-blue-700 dark:text-[#3B82F6]"
      : "bg-zinc-200/70 text-zinc-700 dark:bg-[#1C1C1E] dark:text-[#F2F2F3]";
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      aria-pressed={active}
      aria-label={label}
      title={label}
      className={`flex flex-col items-center gap-1 rounded-xl py-2 text-[10px] font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-40 ${tone}`}
    >
      {icon}
      <span>{label}</span>
    </button>
  );
};

/** Mask, Clip, Alpha, Lock, Copy, Delete for a non-background layer. */
export const LayerActionButtons: FC<{ layer: LayerItem; nonBackgroundCount: number }> = ({ layer, nonBackgroundCount }) => {
  const {
    addLayerMask,
    deleteLayerMask,
    toggleLayerClipping,
    toggleLayerAlphaLock,
    toggleLayerLock,
    duplicateLayer,
    deleteLayer,
  } = useDocumentStore();
  const iconClass = "w-4 h-4";
  return (
    <div className="grid grid-cols-6 gap-1">
      <ActionButton
        label="Mask"
        icon={<CircleDot className={iconClass} />}
        active={layer.mask !== undefined}
        onClick={() => (layer.mask ? deleteLayerMask(layer.id) : addLayerMask(layer.id))}
      />
      <ActionButton
        label="Clip"
        icon={<CornerDownRight className={iconClass} />}
        active={layer.isClipped}
        onClick={() => toggleLayerClipping(layer.id)}
      />
      <ActionButton
        label="Alpha"
        icon={<Grid3x3 className={iconClass} />}
        active={layer.alphaLocked}
        onClick={() => toggleLayerAlphaLock(layer.id)}
      />
      <ActionButton
        label="Lock"
        icon={layer.locked ? <Lock className={iconClass} /> : <LockOpen className={iconClass} />}
        active={layer.locked}
        onClick={() => toggleLayerLock(layer.id)}
      />
      <ActionButton label="Copy" icon={<Copy className={iconClass} />} onClick={() => duplicateLayer(layer.id)} />
      <ActionButton
        label="Delete"
        icon={<Trash2 className={iconClass} />}
        danger
        disabled={!canDeleteLayer(layer, nonBackgroundCount)}
        onClick={() => deleteLayer(layer.id)}
      />
    </div>
  );
};
