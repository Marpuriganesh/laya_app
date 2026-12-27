import type { FC } from "react";
import { studioClient, type StudioOptionDto, type StudioTextureDto } from "@/engine/brush/studio_client";
import { useStudioImage } from "@/ui/hooks/useStudioSnapshot";
import { KritaAbsent, KritaField } from "./KritaSectionFrame";
import { KritaOptionSection } from "./KritaOptionSection";

/** Texture with its Strength curve. Pattern image and file details come from the snapshot. Read-only. */
export const KritaTextureSection: FC<{ texture: StudioTextureDto | null; presetId: string; option: StudioOptionDto | undefined }> = ({
  texture,
  presetId,
  option,
}) => {
  const hasPattern = texture !== null && !texture.patternMissing;
  const image = useStudioImage(hasPattern ? presetId : null, studioClient.patternImage);
  return (
    <KritaOptionSection option={option}>
      <TextureDetails texture={texture} patternImage={image.status === "ready" ? image.url : null} />
    </KritaOptionSection>
  );
};

const TextureDetails: FC<{ texture: StudioTextureDto | null; patternImage: string | null }> = ({ texture, patternImage }) => {
  if (!texture) return <KritaAbsent text="No texture pattern in this preset file." />;
  return (
    <div className="flex flex-col gap-3 pt-2 border-t border-zinc-200 dark:border-white/5">
      <KritaField label="Enabled" value={texture.enabled ? "Yes" : "No"} />
      <KritaField label="Pattern" value={texture.patternFile} />
      <KritaField label="Scale" value={String(texture.scale)} />
      <KritaField label="Brightness" value={String(texture.brightness)} />
      <KritaField label="Contrast" value={String(texture.contrast)} />
      <KritaField label="Invert" value={texture.invert ? "Yes" : "No"} />
      <KritaField label="Mode" value={`Krita mode ${texture.mode}`} />
      {texture.patternMissing && <KritaAbsent text="Pattern file is missing from the patterns folder." />}
      {patternImage && (
        <img src={patternImage} alt={`Pattern ${texture.patternFile}`} className="w-full max-w-full h-auto max-h-40 object-contain rounded border border-zinc-200 dark:border-white/10" />
      )}
    </div>
  );
};
