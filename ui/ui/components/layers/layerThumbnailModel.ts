/** A layer thumbnail ready for a canvas: straight RGBA8 pixels from the Rust engine. */
export interface ThumbnailImage {
  readonly width: number;
  readonly height: number;
  readonly rgba: Uint8ClampedArray<ArrayBuffer>;
}

/** Longest side asked from Rust. Covers the 40px row box at 2x, for both the pixel and mask boxes. */
export const THUMBNAIL_MAX_EDGE = 80;

const HEADER_BYTES = 8;

/**
 * Decodes the `rust_layer_thumbnail` response: width and height as little-endian u32, then RGBA8 bytes.
 * Returns null for a short, mismatched or empty payload, so the row keeps its placeholder.
 */
export function decodeThumbnailBytes(buffer: ArrayBuffer): ThumbnailImage | null {
  if (buffer.byteLength < HEADER_BYTES) return null;
  const header = new DataView(buffer);
  const width = header.getUint32(0, true);
  const height = header.getUint32(4, true);
  const rgba = new Uint8ClampedArray(buffer, HEADER_BYTES);
  if (width === 0 || height === 0 || rgba.length !== width * height * 4) return null;
  return { width, height, rgba };
}
