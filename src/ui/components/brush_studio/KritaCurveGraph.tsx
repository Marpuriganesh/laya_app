import type { FC } from "react";
import type { StudioPointDto } from "@/engine/brush/studio_client";
import { drawableCurvePoints } from "./krita_studio_meta";

/**
 * Small static graph of one sensor curve. Input runs left to right, output bottom to top.
 * An empty curve is drawn as the straight line it means (linear).
 */
export const KritaCurveGraph: FC<{ curve: readonly StudioPointDto[]; label: string }> = ({ curve, label }) => {
  const points = drawableCurvePoints(curve);
  const linePoints = points.length === 0 ? "0,100 100,0" : points.map((p) => `${p.x * 100},${(1 - p.y) * 100}`).join(" ");
  return (
    <svg
      role="img"
      aria-label={`${label} curve`}
      viewBox="0 0 100 100"
      preserveAspectRatio="none"
      className="w-full max-w-full h-16 rounded border border-zinc-200 dark:border-white/10 bg-zinc-50 dark:bg-zinc-800/40 text-blue-600 dark:text-blue-400 overflow-hidden"
    >
      <line x1="0" y1="100" x2="100" y2="0" stroke="currentColor" strokeOpacity="0.2" strokeDasharray="4 4" vectorEffect="non-scaling-stroke" />
      <polyline points={linePoints} fill="none" stroke="currentColor" strokeWidth="2" vectorEffect="non-scaling-stroke" />
    </svg>
  );
};
