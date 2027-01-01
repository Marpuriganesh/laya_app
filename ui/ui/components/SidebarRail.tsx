import { useState, useEffect, useCallback, type FC } from "react";
import { motion } from "motion/react";
import { Undo2, Redo2 } from "lucide-react";
import {
  ratioToBrushSize,
  brushSizeToRatio,
  ratioToOpacity,
  opacityToRatio,
} from "./slider_utils";
import { stepBrushSize, stepOpacity, previewDiameterPx } from "./railSliderMath";
import { SizePresetBar } from "./SizePresetBar";
import {
  addSizePreset,
  loadSizePresets,
  removeSizePreset,
  saveSizePresets,
} from "./brushSizePresets";
import { RailSlider } from "./RailSlider";
import { SliderPopout } from "./SliderPopout";
import { triggerNativeUiRectsSync } from "@/ui/hooks/useNativeUiRectsSync";

interface SidebarRailProps {
  brushSize: number;
  brushOpacity: number;
  onBrushSizeChange: (size: number) => void;
  onBrushOpacityChange: (opacity: number) => void;
  onUndo?: () => void;
  onRedo?: () => void;
  onModifierClick?: () => void;
}

type RailPanel = "size" | "opacity";

/** Popout closes after this long with no press inside it (and no drag in progress). */
const POPOUT_IDLE_MS = 2500;
/** Opacity preview dab is a fixed size; only its alpha follows the value. */
const OPACITY_PREVIEW_PX = 48;

export const SidebarRail: FC<SidebarRailProps> = ({
  brushSize,
  brushOpacity,
  onBrushSizeChange,
  onBrushOpacityChange,
  onUndo,
  onRedo,
  onModifierClick,
}) => {
  const [openPanel, setOpenPanel] = useState<RailPanel | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  // Bumped on every press inside the popout or slider; restarts the idle timer.
  const [activityCount, setActivityCount] = useState(0);
  const recordActivity = useCallback(() => setActivityCount((count) => count + 1), []);
  // True while a preset is pressed: the idle timer must not close the popout mid-press.
  const [isPressingPreset, setIsPressingPreset] = useState(false);
  const [sizePresets, setSizePresets] = useState<number[]>(() => loadSizePresets());
  const commitSizePresets = (next: number[]) => {
    setSizePresets(next);
    saveSizePresets(next);
    recordActivity();
  };

  const opacityPercentage = Math.round(brushOpacity * 100);

  // Perceptual quadratic ratio for brush size (0 to 1)
  const sizeRatio = brushSizeToRatio(brushSize);

  // Linear ratio for opacity (0 to 1)
  const opacityRatio = opacityToRatio(brushOpacity);

  // Idle close: restarts on activity, paused while a handle is dragged or a preset is pressed.
  useEffect(() => {
    if (openPanel === null || isDragging || isPressingPreset) return;
    const timer = setTimeout(() => setOpenPanel(null), POPOUT_IDLE_MS);
    return () => clearTimeout(timer);
  }, [openPanel, isDragging, isPressingPreset, activityCount]);

  // Press outside the sliders (and their popouts) closes the popout.
  useEffect(() => {
    if (openPanel === null) return;
    const closeOnOutsidePress = (event: PointerEvent) => {
      const target = event.target;
      if (target instanceof Element && target.closest("[data-rail-slider]")) return;
      setOpenPanel(null);
    };
    document.addEventListener("pointerdown", closeOnOutsidePress, true);
    return () => document.removeEventListener("pointerdown", closeOnOutsidePress, true);
  }, [openPanel]);

  // Native overlay must learn about the popout's rect when it appears, goes away, or resizes (preset count).
  useEffect(() => {
    triggerNativeUiRectsSync();
  }, [openPanel, sizePresets.length]);

  const openSizePanel = () => {
    setOpenPanel("size");
    recordActivity();
  };
  const openOpacityPanel = () => {
    setOpenPanel("opacity");
    recordActivity();
  };

  const handleSizeRatio = (ratio: number) => onBrushSizeChange(ratioToBrushSize(ratio));
  const handleOpacityRatio = (ratio: number) => onBrushOpacityChange(ratioToOpacity(ratio));

  const stepSize = (deltaPx: number) => {
    onBrushSizeChange(stepBrushSize(brushSize, deltaPx));
    recordActivity();
  };
  const stepOpacityBy = (deltaPercent: number) => {
    onBrushOpacityChange(stepOpacity(brushOpacity, deltaPercent));
    recordActivity();
  };

  const sizePopout =
    openPanel === "size" ? (
      <SliderPopout
        id="size"
        title="Brush size"
        valueText={`${brushSize} px`}
        preview={
          <div
            className="rounded-full bg-zinc-700 dark:bg-[#F2F2F3]"
            style={{ width: previewDiameterPx(brushSize), height: previewDiameterPx(brushSize) }}
          />
        }
        decrementLabel="Decrease brush size"
        incrementLabel="Increase brush size"
        onDecrement={() => stepSize(-1)}
        onIncrement={() => stepSize(1)}
        onActivity={recordActivity}
        footer={
          <SizePresetBar
            presets={sizePresets}
            selectedSize={brushSize}
            onApply={(size) => {
              onBrushSizeChange(size);
              recordActivity();
            }}
            onRemove={(size) => commitSizePresets(removeSizePreset(sizePresets, size))}
            onSave={() => commitSizePresets(addSizePreset(sizePresets, brushSize))}
            onPressChange={setIsPressingPreset}
          />
        }
      />
    ) : null;

  const opacityPopout =
    openPanel === "opacity" ? (
      <SliderPopout
        id="opacity"
        title="Opacity"
        valueText={`${opacityPercentage}%`}
        preview={
          <div
            className="rounded-full bg-zinc-700 dark:bg-[#F2F2F3]"
            style={{ width: OPACITY_PREVIEW_PX, height: OPACITY_PREVIEW_PX, opacity: brushOpacity }}
          />
        }
        decrementLabel="Decrease opacity"
        incrementLabel="Increase opacity"
        onDecrement={() => stepOpacityBy(-1)}
        onIncrement={() => stepOpacityBy(1)}
        onActivity={recordActivity}
      />
    ) : null;

  return (
    <motion.aside
      data-native-ui="sidebar-rail"
      aria-label="Brush dynamics and history rail"
      initial={{ x: -80, opacity: 0 }}
      animate={{ x: 0, opacity: 1 }}
      transition={{ type: "spring", damping: 25, stiffness: 220, delay: 0.15 }}
      className="fixed left-0 top-1/2 -translate-y-1/2 z-20 flex flex-col items-center gap-4 py-4 px-2.5 rounded-r-2xl bg-white/90 dark:bg-zinc-900/90 backdrop-blur-md border-r border-y border-zinc-200 dark:border-white/5 shadow-2xl select-none"
    >
      {/* 1. Brush Size slider */}
      <RailSlider
        label="Brush Size"
        tooltipText={`${brushSize}px`}
        ratio={sizeRatio}
        valueNow={brushSize}
        valueMin={1}
        valueMax={300}
        valueText={`${brushSize} px`}
        onRatioChange={handleSizeRatio}
        onStep={stepSize}
        onOpen={openSizePanel}
        onDragChange={setIsDragging}
        popout={sizePopout}
      />

      {/* 2. Middle Sub-Menu / QuickMenu Modifier Button */}
      <button
        type="button"
        onClick={onModifierClick}
        aria-label="Menu / Modifier Button"
        title="QuickMenu / Sub-Menu"
        className="w-8 h-8 rounded-full bg-zinc-100 hover:bg-zinc-200 dark:bg-zinc-800 dark:hover:bg-zinc-700 active:scale-95 border border-zinc-300 dark:border-white/5 transition-all shadow-sm cursor-pointer"
      />

      {/* 3. Brush Opacity slider */}
      <RailSlider
        label="Brush Opacity"
        tooltipText={`${opacityPercentage}%`}
        ratio={opacityRatio}
        valueNow={opacityPercentage}
        valueMin={0}
        valueMax={100}
        valueText={`${opacityPercentage}%`}
        onRatioChange={handleOpacityRatio}
        onStep={stepOpacityBy}
        onOpen={openOpacityPanel}
        onDragChange={setIsDragging}
        popout={opacityPopout}
      />

      {/* Separator Line */}
      <div className="w-5 h-px bg-zinc-200 dark:bg-zinc-800/80 my-0.5" />

      {/* 4. Undo & Redo Quick Buttons */}
      <div className="flex flex-col gap-1.5">
        <button
          type="button"
          onClick={onUndo}
          aria-label="Undo"
          title="Undo (Ctrl+Z)"
          className="p-1.5 rounded-xl text-zinc-600 hover:text-zinc-900 hover:bg-zinc-200 dark:text-zinc-400 dark:hover:text-zinc-100 dark:hover:bg-zinc-800/80 active:scale-95 transition-all"
        >
          <Undo2 className="w-4 h-4" />
        </button>
        <button
          type="button"
          onClick={onRedo}
          aria-label="Redo"
          title="Redo (Ctrl+Shift+Z)"
          className="p-1.5 rounded-xl text-zinc-600 hover:text-zinc-900 hover:bg-zinc-200 dark:text-zinc-400 dark:hover:text-zinc-100 dark:hover:bg-zinc-800/80 active:scale-95 transition-all"
        >
          <Redo2 className="w-4 h-4" />
        </button>
      </div>
    </motion.aside>
  );
};
