import type { FC } from "react";
import type { StudioTipDto } from "@/engine/brush/studio_client";
import { studioClient } from "@/engine/brush/studio_client";
import { useStudioImage } from "@/ui/hooks/useStudioSnapshot";
import { KritaAbsent, KritaField } from "./KritaSectionFrame";

/** Brush Tip: the tip kind and its parameters, plus the real image for an image tip. Read-only. */
export const KritaTipSection: FC<{ tip: StudioTipDto | null; presetId: string }> = ({ tip, presetId }) => {
  const isImageTip = tip?.kind === "predefined" && !tip.fileMissing;
  const image = useStudioImage(isImageTip ? presetId : null, studioClient.tipImage);
  if (!tip) return <KritaAbsent text="No brush tip in this preset file." />;
  return (
    <div className="flex flex-col gap-3">
      {tip.kind === "auto" ? (
        <>
          <KritaField label="Kind" value="Auto (generated)" />
          <KritaField label="Diameter" value={`${tip.diameter} px`} />
          <KritaField label="Ratio" value={String(tip.ratio)} />
          <KritaField label="Horizontal fade" value={String(tip.hfade)} />
          <KritaField label="Vertical fade" value={String(tip.vfade)} />
          <KritaField label="Mask" value={tip.maskId} />
          <KritaField label="Antialias" value={tip.antialias ? "Yes" : "No"} />
          <KritaField label="Spikes" value={String(tip.spikes)} />
          <KritaField label="Density" value={String(tip.density)} />
          <KritaField label="Randomness" value={String(tip.randomness)} />
        </>
      ) : (
        <>
          <KritaField label="Kind" value={`Image (${tip.brushType})`} />
          <KritaField label="File" value={tip.fileName} />
          <KritaField label="Scale" value={String(tip.scale)} />
          <KritaField label="Image width" value={tip.imageWidth === null ? "unknown" : `${tip.imageWidth} px`} />
          {tip.fileMissing && <KritaAbsent text="Tip file is missing from the brushes folder." />}
          {isImageTip && image.status === "ready" && (
            <img src={image.url} alt={`Brush tip ${tip.fileName}`} className="w-full max-w-full h-auto max-h-40 object-contain rounded border border-zinc-200 dark:border-white/10 bg-zinc-50 dark:bg-zinc-800/40" />
          )}
          {isImageTip && image.status === "missing" && <KritaAbsent text="Tip image could not be decoded." />}
        </>
      )}
      <KritaField label="Angle" value={`${tip.angleRadians} rad`} />
    </div>
  );
};
