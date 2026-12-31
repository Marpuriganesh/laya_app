import {
  useRef,
  useEffect,
  useCallback,
  useState,
  type FC,
  type PointerEvent,
} from "react";
import { Trash2, Wand2, Paintbrush } from "lucide-react";
import { useTheme } from "@/ui/theme/ThemeProvider";
import { studioClient, type StudioStrokePoint } from "@/engine/brush/studio_client";
import { createLatestRunner, type LatestRunner } from "@/engine/brush/latest_render";
import { isDiskPresetId } from "@/engine/drawing_app_engine";
import type { BrushPreset, StrokeSmoothingConfig } from "@/types/brush";
import type { StrokePoint } from "@/types/stroke";
import type { CurvePoint } from "@/engine/math/dynamics_curve";

export interface BrushStudioDrawingPadProps {
  draftPreset: BrushPreset;
  draftSmoothing: StrokeSmoothingConfig;
  draftPressureCurve: CurvePoint[];
  className?: string;
}

/** One disk-preset stroke for the Rust engine to paint. The ink is RGB. */
interface DiskStrokeJob {
  presetId: string;
  points: StudioStrokePoint[];
  ink: [number, number, number];
}

/** Paints one disk stroke from Rust onto the pad. The pixels are the pad size, so they fit the canvas exactly. */
async function paintDiskStroke(canvas: HTMLCanvasElement | null, job: DiskStrokeJob): Promise<void> {
  if (!canvas) return;
  const pixels = await studioClient.strokePreview(job.presetId, canvas.width, canvas.height, job.points, job.ink);
  const ctx = canvas.getContext("2d");
  if (!ctx || pixels.length !== canvas.width * canvas.height * 4) return;
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  ctx.putImageData(new ImageData(pixels, canvas.width, canvas.height), 0, 0);
}

/** Sample points are the same samples as a user stroke: the time is already from the stroke start. */
function sampleToDiskPoint(point: StrokePoint): StudioStrokePoint {
  return { x: point.canvasX, y: point.canvasY, pressure: point.pressure, tiltX: point.tiltX, tiltY: point.tiltY, timeMs: point.timeMs };
}

export const BrushStudioDrawingPad: FC<BrushStudioDrawingPadProps> = ({
  draftPreset,
  className = "",
}) => {
  const containerRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [dimensions, setDimensions] = useState<{ width: number; height: number }>({
    width: 440,
    height: 600,
  });
  const [isReady, setIsReady] = useState(false);
  const { resolvedTheme } = useTheme();

  const isDrawingRef = useRef(false);
  const pointsRef = useRef<StudioStrokePoint[]>([]);
  const strokeStepCountRef = useRef(0);
  const [hasUserDrawn, setHasUserDrawn] = useState(false);

  // Only a disk preset (.kpp) is painted, by Rust from the edited settings. Other brushes show no pad stroke.
  const diskMode = isDiskPresetId(draftPreset.presetId);
  const lastStrokeRef = useRef<StudioStrokePoint[]>([]);
  // Only the newest stroke waits, so fast pointer moves never queue up Rust calls.
  const [diskRunner] = useState<LatestRunner<DiskStrokeJob>>(() => createLatestRunner((job) => paintDiskStroke(canvasRef.current, job)));

  // Sync canvas size with container dimensions via ResizeObserver
  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const { width, height } = entry.contentRect;
        if (width > 50 && height > 50) {
          const w = Math.round(width);
          const h = Math.round(height);
          setDimensions({ width: w, height: h });
        }
      }
    });

    observer.observe(container);
    return () => observer.disconnect();
  }, []);

  // Clear canvas
  const clearCanvas = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    pointsRef.current = [];
    lastStrokeRef.current = [];
    strokeStepCountRef.current = 0;
    setHasUserDrawn(false);
  }, []);

  // Paints `points` (time from the first point) as the pad's stroke. Only disk presets use Rust; others return here.
  const requestDiskStroke = useCallback(
    (points: StudioStrokePoint[]) => {
      if (!diskMode) return;
      const startMs = points[0]?.timeMs ?? 0;
      const ink: [number, number, number] = resolvedTheme === "dark" ? [255, 255, 255] : [24, 24, 27];
      const relative = points.map((point) => ({ ...point, timeMs: point.timeMs - startMs }));
      lastStrokeRef.current = relative;
      diskRunner.request({ presetId: draftPreset.presetId, points: relative, ink });
    },
    [diskMode, diskRunner, draftPreset.presetId, resolvedTheme]
  );

  // Size the pad canvas. A disk stroke is painted again at the new size, since resizing clears the canvas.
  useEffect(() => {
    const { width, height } = dimensions;
    if (width <= 0 || height <= 0) return;
    setIsReady(true);
    const canvas = canvasRef.current;
    if (canvas) {
      canvas.width = width;
      canvas.height = height;
    }
    if (diskMode) requestDiskStroke(lastStrokeRef.current);
  }, [dimensions, diskMode, requestDiskStroke]);

  // Re-paint the stroke when Rust reports a brush change (Studio edit, save, or preset load) for this preset.
  useEffect(() => {
    if (!diskMode) return;
    const presetId = draftPreset.presetId;
    const unlisten = studioClient.onBrushChanged((snapshot) => {
      if (snapshot.presetId === presetId) requestDiskStroke(lastStrokeRef.current);
    });
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [diskMode, draftPreset.presetId, requestDiskStroke]);

  // Simulated Procreate S-Curve stroke
  const handleDrawSampleStroke = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    clearCanvas();

    const w = canvas.width;
    const h = canvas.height;
    const steps = 90;
    const points: StrokePoint[] = [];

    for (let i = 0; i <= steps; i++) {
      const t = i / steps;
      // Fluid S-curve trajectory
      const x = w * (0.2 + 0.6 * t + Math.sin(t * Math.PI * 2) * 0.16);
      const y = h * (0.15 + 0.7 * t);

      // Stylus pressure ramp
      const pressure = Math.pow(Math.sin(t * Math.PI), 0.75) * 0.85 + 0.15;
      const tiltX = Math.sin(t * Math.PI) * 0.6;
      const tiltY = Math.cos(t * Math.PI * 2) * 0.3;

      points.push({
        canvasX: x,
        canvasY: y,
        pressure,
        tiltX,
        tiltY,
        rotation: t * Math.PI,
        timeMs: i * 16.6,
        speed: 400 + Math.sin(t * Math.PI) * 1000,
      });
    }

    if (diskMode) requestDiskStroke(points.map(sampleToDiskPoint));
    setHasUserDrawn(true);
  }, [clearCanvas, diskMode, requestDiskStroke]);

  // Automatically draw a sample stroke initially if empty
  useEffect(() => {
    if (isReady && !hasUserDrawn) {
      handleDrawSampleStroke();
    }
  }, [isReady, handleDrawSampleStroke, hasUserDrawn]);

  // Pointer event drawing
  const getCanvasCoords = (e: PointerEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (!canvas) return { x: 0, y: 0 };
    const rect = canvas.getBoundingClientRect();
    const scaleX = canvas.width / rect.width;
    const scaleY = canvas.height / rect.height;
    return {
      x: (e.clientX - rect.left) * scaleX,
      y: (e.clientY - rect.top) * scaleY,
    };
  };

  const handlePointerDown = (e: PointerEvent<HTMLCanvasElement>) => {
    e.preventDefault();
    e.stopPropagation();
    const canvas = canvasRef.current;
    if (!canvas) return;
    canvas.setPointerCapture(e.pointerId);

    const { x, y } = getCanvasCoords(e);
    const pressure = e.pointerType === "mouse" ? (e.buttons === 1 ? 0.7 : 0.0) : Math.max(0.01, e.pressure);

    isDrawingRef.current = true;
    setHasUserDrawn(true);
    const now = performance.now();
    pointsRef.current = [{ x, y, pressure, tiltX: (e.tiltX || 0) / 90, tiltY: (e.tiltY || 0) / 90, timeMs: now }];
    strokeStepCountRef.current = 0;
    requestDiskStroke(pointsRef.current);
  };

  const handlePointerMove = (e: PointerEvent<HTMLCanvasElement>) => {
    if (!isDrawingRef.current) return;
    e.preventDefault();
    e.stopPropagation();
    const canvas = canvasRef.current;
    if (!canvas) return;

    const { x, y } = getCanvasCoords(e);
    const pressure = e.pointerType === "mouse" ? (e.buttons === 1 ? 0.7 : 0.0) : Math.max(0.01, e.pressure);

    const now = performance.now();
    pointsRef.current.push({ x, y, pressure, tiltX: (e.tiltX || 0) / 90, tiltY: (e.tiltY || 0) / 90, timeMs: now });
    strokeStepCountRef.current++;
    requestDiskStroke(pointsRef.current);
  };

  const handlePointerUp = (e: PointerEvent<HTMLCanvasElement>) => {
    if (!isDrawingRef.current) return;
    e.preventDefault();
    e.stopPropagation();
    isDrawingRef.current = false;
    requestDiskStroke(pointsRef.current);

    const canvas = canvasRef.current;
    if (canvas && canvas.hasPointerCapture(e.pointerId)) {
      canvas.releasePointerCapture(e.pointerId);
    }
  };

  return (
    <div
      ref={containerRef}
      className={`flex flex-col h-full w-full bg-zinc-900/90 dark:bg-zinc-950/80 relative overflow-hidden select-none ${className}`}
    >
      {/* Top Pad Header Controls */}
      <div className="flex items-center justify-between px-4 py-2.5 bg-zinc-800/40 dark:bg-zinc-900/40 border-b border-zinc-200/10 dark:border-white/5 backdrop-blur-xs shrink-0 z-10">
        <div className="flex items-center gap-2">
          <Paintbrush className="w-3.5 h-3.5 text-zinc-400" />
          <span className="text-xs font-semibold text-zinc-200 tracking-wide">
            Drawing Pad
          </span>
        </div>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={handleDrawSampleStroke}
            title="Generate sample stroke"
            aria-label="Generate sample stroke"
            className="flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-zinc-300 hover:text-white bg-zinc-700/40 hover:bg-zinc-700/70 border border-white/5 transition-all cursor-pointer"
          >
            <Wand2 className="w-3 h-3 text-blue-400" />
            <span>Sample</span>
          </button>

          <button
            type="button"
            onClick={clearCanvas}
            title="Clear drawing pad"
            aria-label="Clear drawing pad"
            className="flex items-center gap-1 px-2 py-1 rounded-lg text-[11px] font-medium text-zinc-300 hover:text-red-400 bg-zinc-700/40 hover:bg-red-500/10 border border-white/5 transition-all cursor-pointer"
          >
            <Trash2 className="w-3 h-3" />
            <span>Clear</span>
          </button>
        </div>
      </div>

      {/* Interactive Canvas Area */}
      <div className="flex-1 relative flex items-center justify-center overflow-hidden cursor-crosshair">
        <canvas
          ref={canvasRef}
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerCancel={handlePointerUp}
          className="touch-none block"
          style={{
            width: `${dimensions.width}px`,
            height: `${dimensions.height}px`,
          }}
        />
      </div>
    </div>
  );
};
