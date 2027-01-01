/**
 * Row icon: the brush's own Krita icon, the PNG stored inside its `.kpp`, shown at 52px with a small radius.
 * A brush without a valid PNG, or whose image fails to decode, gets a neutral box with a brush glyph.
 * The object URL is made for the PNG bytes and revoked when the bytes change or the row unmounts.
 */

import { useEffect, useMemo, useState, type FC } from "react";
import { Brush } from "lucide-react";
import type { BrushPreset } from "@/types/brush";

/** Icon square size in CSS pixels. */
const THUMBNAIL_CSS_SIZE = 52;

/** First bytes of every PNG file. A `.kpp` thumbnail without them is not a picture. */
const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47];

const isPngBytes = (bytes: Uint8Array | null | undefined): bytes is Uint8Array =>
  bytes !== null && bytes !== undefined && bytes.length > PNG_SIGNATURE.length && PNG_SIGNATURE.every((byte, i) => bytes[i] === byte);

export interface BrushLibraryThumbnailProps {
  preset: BrushPreset;
  /** Coming-soon brushes cannot be painted yet, so their icon is dimmed. */
  dimmed: boolean;
}

export const BrushLibraryThumbnail: FC<BrushLibraryThumbnailProps> = ({ preset, dimmed }) => {
  const bytes = preset.thumbnailPngData;
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const imageUrl = useMemo(
    () => (isPngBytes(bytes) ? URL.createObjectURL(new Blob([bytes as BlobPart], { type: "image/png" })) : null),
    [bytes],
  );

  useEffect(() => () => {
    if (imageUrl !== null) URL.revokeObjectURL(imageUrl);
  }, [imageUrl]);

  const shownUrl = imageUrl !== null && imageUrl !== failedUrl ? imageUrl : null;
  const dimClass = dimmed ? "opacity-50" : "";

  return (
    <span
      style={{ width: THUMBNAIL_CSS_SIZE, height: THUMBNAIL_CSS_SIZE }}
      className={`flex shrink-0 items-center justify-center overflow-hidden rounded-md ${dimClass}`}
    >
      {shownUrl !== null ? (
        <img
          src={shownUrl}
          alt=""
          draggable={false}
          onError={() => setFailedUrl(shownUrl)}
          className="w-full h-full object-contain"
        />
      ) : (
        <span aria-hidden="true" className="flex w-full h-full items-center justify-center bg-zinc-100 dark:bg-white/10 text-zinc-400">
          <Brush className="w-5 h-5" />
        </span>
      )}
    </span>
  );
};
