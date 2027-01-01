import { useEffect, useRef, type FC } from "react";
import type { ThumbnailImage } from "@/ui/components/layers/layerThumbnailModel";

export interface LayerThumbnailProps {
  /** "pixels" is the 52x40 paper box; "mask" is the 28x40 white mask box. */
  variant?: "pixels" | "mask";
  /** Accent ring marks the edit target. */
  ringed?: boolean;
  /** Solid fill, used for the background colour swatch when no image is known yet. */
  fill?: string;
  /** Layer content or mask from Rust. Shown inside the box; the paper shows through transparent pixels. */
  image?: ThumbnailImage;
}

/** Draws Rust's straight RGBA pixels. The bytes are only displayed here, never edited. */
const ThumbnailCanvas: FC<{ image: ThumbnailImage }> = ({ image }) => {
  const canvasRef = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    const context = canvas?.getContext("2d");
    if (!canvas || !context) return;
    canvas.width = image.width;
    canvas.height = image.height;
    context.putImageData(new ImageData(image.rgba, image.width, image.height), 0, 0);
  }, [image]);

  return <canvas ref={canvasRef} className="block h-full w-full object-contain" />;
};

/** Layer box: the real thumbnail once Rust has sent one, otherwise an empty paper placeholder. */
export const LayerThumbnail: FC<LayerThumbnailProps> = ({ variant = "pixels", ringed = false, fill, image }) => {
  const sizeClass = variant === "mask" ? "h-10 w-7" : "h-10 w-[52px]";
  const paperClass = variant === "mask" ? "bg-white" : "bg-[#F4F3EF]";
  const ringClass = ringed ? "ring-2 ring-blue-500" : "ring-1 ring-black/10 dark:ring-white/10";
  return (
    <div
      aria-hidden="true"
      className={`shrink-0 overflow-hidden rounded-lg ${sizeClass} ${paperClass} ${ringClass}`}
      style={fill ? { backgroundColor: fill } : undefined}
    >
      {image && <ThumbnailCanvas image={image} />}
    </div>
  );
};
