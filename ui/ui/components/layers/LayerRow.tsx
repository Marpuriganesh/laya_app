import { type FC, type KeyboardEvent, type MouseEvent } from "react";
import { CornerDownRight, Eye, EyeOff, Lock, PenTool, ShieldCheck } from "lucide-react";
import { useDocumentStore } from "@/ui/hooks/useDocumentStore";
import type { LayerItem } from "@/types/layer";
import { LayerThumbnail } from "@/ui/components/layers/LayerThumbnail";
import { LayerNameField } from "@/ui/components/layers/LayerNameField";
import { blendModeCode } from "@/ui/components/layers/layerRowModel";
import type { ThumbnailImage } from "@/ui/components/layers/layerThumbnailModel";

export interface LayerRowProps {
  layer: LayerItem;
  isActive: boolean;
  isDrawerOpen: boolean;
  /** Called on a single click; the parent decides between select and drawer toggle. */
  onRowClick: () => void;
  /** Layer content from Rust, when fetched. */
  thumbnail?: ThumbnailImage;
  /** Mask from Rust, when the layer has a mask and it is fetched. */
  maskThumbnail?: ThumbnailImage;
}

/** Row marks: alpha lock, locked, vector. Shown in a fixed order, muted. */
const LayerMarks: FC<{ layer: LayerItem }> = ({ layer }) => (
  <>
    {layer.alphaLocked && <ShieldCheck aria-label="Alpha locked" className="w-3 h-3 shrink-0 text-zinc-500 dark:text-[#8E8E93]" />}
    {layer.locked && <Lock aria-label="Locked" className="w-3 h-3 shrink-0 text-zinc-500 dark:text-[#8E8E93]" />}
    {layer.kind === "vector" && <PenTool aria-label="Vector layer" className="w-3 h-3 shrink-0 text-zinc-500 dark:text-[#8E8E93]" />}
  </>
);

export const LayerRow: FC<LayerRowProps> = ({ layer, isActive, isDrawerOpen, onRowClick, thumbnail, maskThumbnail }) => {
  const { toggleLayerVisibility, renameLayer, setLayerEditTarget, setActiveLayerId } = useDocumentStore();
  const isBackground = layer.isBackground === true;
  const isMaskTarget = layer.mask !== undefined && layer.activeTarget === "mask";
  const displayName = isBackground ? "Background" : layer.name;

  // Ignore the second click of a double-click so renaming does not toggle the drawer twice.
  const handleClick = (e: MouseEvent<HTMLDivElement>) => {
    if (e.detail > 1) return;
    onRowClick();
  };

  const handleKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget) return;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onRowClick();
    }
  };

  const handleMaskClick = (e: MouseEvent<HTMLButtonElement>) => {
    e.stopPropagation();
    if (!isActive) setActiveLayerId(layer.id);
    setLayerEditTarget(layer.id, isMaskTarget ? "pixels" : "mask");
  };

  const handleVisibilityClick = (e: MouseEvent<HTMLButtonElement>) => {
    e.stopPropagation();
    toggleLayerVisibility(layer.id);
  };

  const rowTone = isActive
    ? "bg-blue-500/15 dark:bg-[#3B82F6]/20"
    : "hover:bg-zinc-200/60 dark:hover:bg-white/5";
  const indent = layer.isClipped ? "pl-[18px]" : "pl-4";
  const separator = isBackground ? "mt-2 border-t border-zinc-200 dark:border-white/10" : "";

  return (
    <div
      role="button"
      tabIndex={0}
      aria-pressed={isActive}
      aria-expanded={isActive && !isBackground ? isDrawerOpen : undefined}
      onClick={handleClick}
      onKeyDown={handleKeyDown}
      className={`flex h-14 w-full cursor-pointer items-center gap-2 rounded-xl pr-3 transition-colors ${indent} ${rowTone} ${separator}`}
    >
      {layer.isClipped && <CornerDownRight aria-label="Clipped to layer below" className="w-3.5 h-3.5 shrink-0 text-blue-500" />}
      {isBackground ? (
        <LayerThumbnail fill={layer.backgroundColor ?? "#FFFFFF"} image={thumbnail} />
      ) : (
        <LayerThumbnail ringed={isActive && !isMaskTarget} image={thumbnail} />
      )}
      {layer.mask && !isBackground && (
        <button
          type="button"
          onClick={handleMaskClick}
          aria-label={isMaskTarget ? "Editing mask, switch to pixels" : "Editing pixels, switch to mask"}
          aria-pressed={isMaskTarget}
          title={isMaskTarget ? "Editing mask (click to edit pixels)" : "Editing pixels (click to edit mask)"}
          className="shrink-0 rounded-lg"
        >
          <LayerThumbnail variant="mask" ringed={isActive && isMaskTarget} image={maskThumbnail} />
        </button>
      )}
      <div className="flex min-w-0 flex-1 items-center gap-1.5">
        <LayerNameField
          name={displayName}
          muted={!layer.visible}
          editable={!isBackground}
          onRename={(name) => renameLayer(layer.id, name)}
        />
        {!isBackground && <LayerMarks layer={layer} />}
      </div>
      {!isBackground && (
        <span className="w-4 shrink-0 text-center text-[11px] font-medium text-zinc-500 dark:text-[#8E8E93]">
          {blendModeCode(layer.blendMode)}
        </span>
      )}
      <button
        type="button"
        onClick={handleVisibilityClick}
        aria-label={layer.visible ? "Hide layer" : "Show layer"}
        title={layer.visible ? "Hide layer" : "Show layer"}
        className="shrink-0 rounded-md p-1 text-zinc-600 hover:bg-zinc-200 dark:text-[#F2F2F3] dark:hover:bg-white/10"
      >
        {layer.visible ? <Eye className="w-[18px] h-[18px]" /> : <EyeOff className="w-[18px] h-[18px] text-zinc-400 dark:text-[#5A5A60]" />}
      </button>
    </div>
  );
};
