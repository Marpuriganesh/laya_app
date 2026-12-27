import type { FC } from "react";
import { RotateCcw } from "lucide-react";
import type {
  BrushPreset,
  StrokeSmoothingConfig,
  PullStringConfig,
  MovingAverageConfig,
} from "@/types/brush";
import {
  DEFAULT_PULL_STRING_CONFIG,
  DEFAULT_MOVING_AVERAGE_CONFIG,
} from "@/types/brush";
import type { CurvePoint } from "@/engine/math/dynamics_curve";
import { createLinearCurve } from "@/engine/math/dynamics_curve";
import { CurveEditor } from "@/ui/components/CurveEditor";
import { BrushStrokePreview } from "@/ui/components/BrushStrokePreview";
import type { BrushStudioInspectorCategoryId } from "./BrushStudioTypes";


export interface BrushStudioInspectorProps {
  category: BrushStudioInspectorCategoryId;
  draftPreset: BrushPreset;
  draftSmoothing: StrokeSmoothingConfig;
  draftPressureCurve: CurvePoint[];
  onUpdateSmoothing: (smoothing: Partial<StrokeSmoothingConfig>) => void;
  onUpdatePressureCurve: (curve: CurvePoint[]) => void;
  onUpdateMetadata: (meta: { displayName?: string; tags?: string[] }) => void;
  onRevertToInitial: () => void;
}

export const BrushStudioInspector: FC<BrushStudioInspectorProps> = ({
  category,
  draftPreset,
  draftSmoothing,
  draftPressureCurve,
  onUpdateSmoothing,
  onUpdatePressureCurve,
  onUpdateMetadata,
  onRevertToInitial,
}) => {
  const params = draftPreset.engineParameters.engineId === "pixelbrush"
    ? draftPreset.engineParameters
    : null;


  // 2. Stabilization Inspector
  if (category === "stabilization") {
    const pullString: PullStringConfig =
      draftSmoothing.pullString ?? DEFAULT_PULL_STRING_CONFIG;
    const movingAverage: MovingAverageConfig =
      draftSmoothing.movingAverage ?? DEFAULT_MOVING_AVERAGE_CONFIG;

    return (
      <div className="flex flex-col gap-6 p-6">
        <div>
          <h3 className="text-base font-bold text-zinc-900 dark:text-zinc-100">Stabilization</h3>
          <p className="text-xs text-zinc-500 dark:text-zinc-400 mt-0.5">Smooth handwriting and eliminate hand tremors</p>
        </div>

        {/* Pull String (Streamline Leash) */}
        <div className="flex flex-col gap-3 p-4 rounded-xl bg-zinc-50 dark:bg-zinc-800/40 border border-zinc-200 dark:border-white/5">
          <div className="flex items-center justify-between">
            <span className="text-xs font-semibold text-zinc-800 dark:text-zinc-200">Streamline (Pull String Leash)</span>
            <input
              type="checkbox"
              checked={pullString.enabled}
              onChange={(e) => onUpdateSmoothing({ pullString: { ...pullString, enabled: e.target.checked } })}
              className="accent-blue-600 w-4 h-4 rounded cursor-pointer"
            />
          </div>

          {pullString.enabled && (
            <div className="flex flex-col gap-3 pt-2">
              <div className="flex flex-col gap-1">
                <div className="flex justify-between text-xs">
                  <span className="text-zinc-600 dark:text-zinc-400">Leash Length</span>
                  <span className="font-mono text-zinc-500">{pullString.maxStringLength}px</span>
                </div>
                <input
                  type="range"
                  min={10}
                  max={480}
                  value={pullString.maxStringLength}
                  onChange={(e) => onUpdateSmoothing({ pullString: { ...pullString, maxStringLength: Number(e.target.value) } })}
                  className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
                />
              </div>

              <div className="flex flex-col gap-1">
                <div className="flex justify-between text-xs">
                  <span className="text-zinc-600 dark:text-zinc-400">Catch-Up Responsiveness</span>
                  <span className="font-mono text-zinc-500">{Math.round(pullString.catchUpSpeed * 100)}%</span>
                </div>
                <input
                  type="range"
                  min={0.05}
                  max={0.5}
                  step={0.01}
                  value={pullString.catchUpSpeed}
                  onChange={(e) => onUpdateSmoothing({ pullString: { ...pullString, catchUpSpeed: Number(e.target.value) } })}
                  className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
                />
              </div>

              <div className="flex flex-col gap-1">
                <div className="flex justify-between text-xs">
                  <span className="text-zinc-600 dark:text-zinc-400">Leash Weight (Slow Stroke Inertia)</span>
                  <span className="font-mono text-zinc-500">{Math.round((pullString.weight ?? 0.0) * 100)}%</span>
                </div>
                <input
                  type="range"
                  min={0}
                  max={1.0}
                  step={0.02}
                  value={pullString.weight ?? 0.0}
                  onChange={(e) => onUpdateSmoothing({ pullString: { ...pullString, weight: Number(e.target.value) } })}
                  className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
                  title="Maintains leash distance during slow stylus movements to filter hand tremors"
                />
                <p className="text-[10px] text-zinc-500 dark:text-zinc-400">
                  Eliminates micro-wobbles during slow, deliberate stylus strokes.
                </p>
              </div>

              <div className="flex items-center justify-between pt-2 border-t border-zinc-200/60 dark:border-white/5">
                <div className="flex flex-col pr-2">
                  <span className="text-xs font-medium text-zinc-700 dark:text-zinc-300">Catch-Up on Release</span>
                  <span className="text-[10px] text-zinc-500 dark:text-zinc-400">
                    Snap leash to pen lift position (disabled to eliminate thin flick tails)
                  </span>
                </div>
                <input
                  type="checkbox"
                  checked={pullString.connectToTipOnRelease ?? false}
                  onChange={(e) => onUpdateSmoothing({ pullString: { ...pullString, connectToTipOnRelease: e.target.checked } })}
                  className="accent-blue-600 w-4 h-4 rounded cursor-pointer shrink-0"
                />
              </div>
            </div>
          )}
        </div>

        {/* Moving Average */}
        <div className="flex flex-col gap-3 p-4 rounded-xl bg-zinc-50 dark:bg-zinc-800/40 border border-zinc-200 dark:border-white/5">
          <div className="flex items-center justify-between">
            <span className="text-xs font-semibold text-zinc-800 dark:text-zinc-200">Moving Average (Line Art Smoothing)</span>
            <input
              type="checkbox"
              checked={movingAverage.enabled}
              onChange={(e) => onUpdateSmoothing({ movingAverage: { ...movingAverage, enabled: e.target.checked } })}
              className="accent-blue-600 w-4 h-4 rounded cursor-pointer"
            />
          </div>

          {movingAverage.enabled && (
            <div className="flex flex-col gap-3 pt-2">
              <div className="flex flex-col gap-1">
                <div className="flex justify-between text-xs">
                  <span className="text-zinc-600 dark:text-zinc-400">Smoothing Window</span>
                  <span className="font-mono text-zinc-500">{movingAverage.windowMs} ms</span>
                </div>
                <input
                  type="range"
                  min={0}
                  max={2000}
                  step={10}
                  value={movingAverage.windowMs}
                  onChange={(e) => onUpdateSmoothing({ movingAverage: { ...movingAverage, windowMs: Number(e.target.value) } })}
                  className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
                />
              </div>

              <div className="flex flex-col gap-1">
                <div className="flex justify-between text-xs">
                  <span className="text-zinc-600 dark:text-zinc-400">Smoothing Weight (Low Speed Authority)</span>
                  <span className="font-mono text-zinc-500">{Math.round((movingAverage.weight ?? 0.0) * 100)}%</span>
                </div>
                <input
                  type="range"
                  min={0}
                  max={1.0}
                  step={0.02}
                  value={movingAverage.weight ?? 0.0}
                  onChange={(e) => onUpdateSmoothing({ movingAverage: { ...movingAverage, weight: Number(e.target.value) } })}
                  className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
                  title="Preserves moving average filtering when slowing down or in tight corners"
                />
                <p className="text-[10px] text-zinc-500 dark:text-zinc-400">
                  Guarantees continuous tremor reduction even at near-zero stylus speed.
                </p>
              </div>
            </div>
          )}
        </div>

        {/* Pressure Smoothing */}
        <div className="flex flex-col gap-2">
          <div className="flex justify-between items-center text-xs">
            <span className="font-medium text-zinc-700 dark:text-zinc-300">Pressure Smoothing</span>
            <span className="font-mono text-zinc-500">{Math.round((pullString.pressureSmoothing ?? 0) * 100)}%</span>
          </div>
          <input
            type="range"
            min={0}
            max={0.9}
            step={0.02}
            value={pullString.pressureSmoothing ?? 0}
            onChange={(e) => onUpdateSmoothing({ pullString: { ...pullString, pressureSmoothing: Number(e.target.value) } })}
            className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
          />
        </div>
      </div>
    );
  }

  // 3. Taper Inspector
  if (category === "taper") {
    return (
      <div className="flex flex-col gap-6 p-6">
        <div>
          <h3 className="text-base font-bold text-zinc-900 dark:text-zinc-100">Taper</h3>
          <p className="text-xs text-zinc-500 dark:text-zinc-400 mt-0.5">Naturally taper stroke start and end tails</p>
        </div>

        <div className="flex flex-col gap-2">
          <div className="flex justify-between items-center text-xs">
            <span className="font-medium text-zinc-700 dark:text-zinc-300">Pressure Taper</span>
            <span className="font-mono text-zinc-500">{params?.sizeDynamics?.isEnabled ? "Active" : "None"}</span>
          </div>
          <input
            type="range"
            min={0}
            max={100}
            defaultValue={50}
            className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
          />
        </div>

        <div className="flex flex-col gap-2">
          <div className="flex justify-between items-center text-xs">
            <span className="font-medium text-zinc-700 dark:text-zinc-300">Touch Taper</span>
            <span className="font-mono text-zinc-500">25%</span>
          </div>
          <input
            type="range"
            min={0}
            max={100}
            defaultValue={25}
            className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
          />
        </div>
      </div>
    );
  }

  // 7. Wet Mix Inspector
  if (category === "wet_mix") {
    return (
      <div className="flex flex-col gap-6 p-6">
        <div>
          <h3 className="text-base font-bold text-zinc-900 dark:text-zinc-100">Wet Mix</h3>
          <p className="text-xs text-zinc-500 dark:text-zinc-400 mt-0.5">Natural media color dilution and blending</p>
        </div>

        <div className="flex flex-col gap-2">
          <div className="flex justify-between items-center text-xs">
            <span className="font-medium text-zinc-700 dark:text-zinc-300">Dilution</span>
            <span className="font-mono text-zinc-500">None</span>
          </div>
          <input
            type="range"
            min={0}
            max={100}
            defaultValue={0}
            className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
          />
        </div>

        <div className="flex flex-col gap-2">
          <div className="flex justify-between items-center text-xs">
            <span className="font-medium text-zinc-700 dark:text-zinc-300">Charge</span>
            <span className="font-mono text-zinc-500">100%</span>
          </div>
          <input
            type="range"
            min={0}
            max={100}
            defaultValue={100}
            className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
          />
        </div>

        <div className="flex flex-col gap-2">
          <div className="flex justify-between items-center text-xs">
            <span className="font-medium text-zinc-700 dark:text-zinc-300">Pull</span>
            <span className="font-mono text-zinc-500">50%</span>
          </div>
          <input
            type="range"
            min={0}
            max={100}
            defaultValue={50}
            className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
          />
        </div>
      </div>
    );
  }

  // 8. Color Dynamics Inspector
  if (category === "color_dynamics") {
    return (
      <div className="flex flex-col gap-6 p-6">
        <div>
          <h3 className="text-base font-bold text-zinc-900 dark:text-zinc-100">Color dynamics</h3>
          <p className="text-xs text-zinc-500 dark:text-zinc-400 mt-0.5">Per-dab hue, saturation, and luminance variation</p>
        </div>

        <div className="flex flex-col gap-2">
          <div className="flex justify-between items-center text-xs">
            <span className="font-medium text-zinc-700 dark:text-zinc-300">Hue Jitter</span>
            <span className="font-mono text-zinc-500">None</span>
          </div>
          <input
            type="range"
            min={0}
            max={100}
            defaultValue={0}
            className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
          />
        </div>

        <div className="flex flex-col gap-2">
          <div className="flex justify-between items-center text-xs">
            <span className="font-medium text-zinc-700 dark:text-zinc-300">Saturation Jitter</span>
            <span className="font-mono text-zinc-500">None</span>
          </div>
          <input
            type="range"
            min={0}
            max={100}
            defaultValue={0}
            className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
          />
        </div>
      </div>
    );
  }

  // 10. Stylus Settings (Tilt Dynamics & Pressure Sensitivity)
  if (category === "apple_pencil") {
    return (
      <div className="flex flex-col gap-6 p-6">
        <div>
          <h3 className="text-base font-bold text-zinc-900 dark:text-zinc-100">Stylus Settings</h3>
          <p className="text-xs text-zinc-500 dark:text-zinc-400 mt-0.5">Stylus tilt dynamics, hardware sensitivity, and pressure response curve</p>
        </div>

        {/* Flow & Bleed (Matching Image 1 top) */}
        <div className="flex flex-col gap-4">
          <div className="flex flex-col gap-1.5">
            <div className="flex justify-between items-center text-xs">
              <span className="font-medium text-zinc-700 dark:text-zinc-300">Bleed</span>
              <span className="font-mono text-zinc-500">None</span>
            </div>
            <input
              type="range"
              min={0}
              max={100}
              defaultValue={0}
              className="w-full accent-blue-600 h-1.5 bg-zinc-200 dark:bg-zinc-700 rounded-lg cursor-pointer"
            />
          </div>
        </div>

        {/* Tilt Arc & Properties (Matching Image 1) */}
        <div className="flex flex-col gap-4 pt-4 border-t border-zinc-200 dark:border-zinc-800/60">
          <h4 className="text-xs font-bold text-zinc-800 dark:text-zinc-200 uppercase tracking-wider">
            Tilt
          </h4>

          {/* Tilt mapping edited through Krita sensor curves; no separate editor yet. */}
          <p className="text-xs text-zinc-500 dark:text-zinc-400">Tilt mapping: Work in progress</p>

          {/* Size Compression Toggle */}
          <div className="flex items-center justify-between text-xs pt-1">
            <span className="text-zinc-700 dark:text-zinc-300 font-medium">Size compression</span>
            <input
              type="checkbox"
              defaultChecked={true}
              className="accent-blue-600 w-4 h-4 rounded cursor-pointer"
            />
          </div>
        </div>

        {/* Global Pressure Transfer Curve */}
        <div className="flex flex-col gap-3 p-4 rounded-xl bg-zinc-50 dark:bg-zinc-800/40 border border-zinc-200 dark:border-white/5">
          <div className="flex items-center justify-between">
            <span className="text-xs font-semibold text-zinc-800 dark:text-zinc-200">Global Pressure Transfer Curve</span>
            <button
              type="button"
              onClick={() => onUpdatePressureCurve(createLinearCurve())}
              title="Reset curve to linear 1:1"
              className="flex items-center gap-1 text-[11px] text-zinc-500 hover:text-zinc-900 dark:hover:text-zinc-200 cursor-pointer"
            >
              <RotateCcw className="w-3 h-3" />
              <span>Reset</span>
            </button>
          </div>

          <div className="w-full max-w-md pt-1">
            <CurveEditor
              value={draftPressureCurve}
              onChange={onUpdatePressureCurve}
              inputLabel="Stylus Pressure"
              outputLabel="Engine Response"
              showPresets={true}
            />
          </div>
        </div>
      </div>
    );
  }

  // 11. Properties Inspector
  if (category === "properties") {
    return (
      <div className="flex flex-col gap-6 p-6">
        <div>
          <h3 className="text-base font-bold text-zinc-900 dark:text-zinc-100">Brush Properties</h3>
          <p className="text-xs text-zinc-500 dark:text-zinc-400 mt-0.5">Stroke preview</p>
        </div>

        {/* Preview Thumbnail */}
        <div className="p-4 rounded-xl bg-zinc-50 dark:bg-zinc-800/40 border border-zinc-200 dark:border-white/5 flex flex-col gap-2">
          <span className="text-xs font-semibold text-zinc-800 dark:text-zinc-200">Brush Stroke Preview</span>
          <div className="h-10 flex items-center">
            <BrushStrokePreview preset={draftPreset} width={240} height={36} />
          </div>
        </div>
      </div>
    );
  }

  // 12. About this brush
  return (
    <div className="flex flex-col gap-6 p-6">
      <div>
        <h3 className="text-base font-bold text-zinc-900 dark:text-zinc-100">About this brush</h3>
        <p className="text-xs text-zinc-500 dark:text-zinc-400 mt-0.5">Metadata, preset naming, and reset controls</p>
      </div>

      <div className="flex flex-col gap-2">
        <label className="text-xs font-medium text-zinc-700 dark:text-zinc-300">Brush Name</label>
        <input
          type="text"
          value={draftPreset.displayName}
          onChange={(e) => onUpdateMetadata({ displayName: e.target.value })}
          className="w-full px-3 py-2 text-xs rounded-lg border border-zinc-200 dark:border-zinc-700 bg-white dark:bg-zinc-800 text-zinc-900 dark:text-zinc-100 focus:outline-none focus:ring-1 focus:ring-blue-500"
          placeholder="Brush preset name"
        />
      </div>

      <div className="flex flex-col gap-2">
        <label className="text-xs font-medium text-zinc-700 dark:text-zinc-300">Tags</label>
        <div className="text-xs text-zinc-500 dark:text-zinc-400">
          {draftPreset.tags.join(" • ")}
        </div>
      </div>

      <div className="pt-4 border-t border-zinc-200 dark:border-zinc-800">
        <button
          type="button"
          onClick={onRevertToInitial}
          className="flex items-center gap-2 px-4 py-2 rounded-xl text-xs font-semibold border border-zinc-200 dark:border-zinc-700 bg-white dark:bg-zinc-800 text-zinc-700 dark:text-zinc-300 hover:bg-zinc-50 dark:hover:bg-zinc-700 transition-colors cursor-pointer"
        >
          <RotateCcw className="w-3.5 h-3.5" />
          <span>Reset Brush to Baseline</span>
        </button>
      </div>
    </div>
  );
};
