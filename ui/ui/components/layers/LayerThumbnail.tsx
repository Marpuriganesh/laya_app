import type { FC } from "react";

export interface LayerThumbnailProps {
  /** "pixels" is the 52x40 paper box; "mask" is the 28x40 white mask box. */
  variant?: "pixels" | "mask";
  /** Accent ring marks the edit target. */
  ringed?: boolean;
  /** Solid fill, used for the background colour swatch. */
  fill?: string;
}

/** Plain paper placeholder. Artwork rendering is added in a later step. */
export const LayerThumbnail: FC<LayerThumbnailProps> = ({ variant = "pixels", ringed = false, fill }) => {
  const sizeClass = variant === "mask" ? "h-10 w-7" : "h-10 w-[52px]";
  const paperClass = variant === "mask" ? "bg-white" : "bg-[#F4F3EF]";
  const ringClass = ringed ? "ring-2 ring-blue-500" : "ring-1 ring-black/10 dark:ring-white/10";
  return (
    <div
      aria-hidden="true"
      className={`shrink-0 rounded-lg ${sizeClass} ${paperClass} ${ringClass}`}
      style={fill ? { backgroundColor: fill } : undefined}
    />
  );
};
