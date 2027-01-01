import { describe, expect, it } from "vitest";
import { decodeThumbnailBytes } from "@/ui/components/layers/layerThumbnailModel";

function payload(width: number, height: number, rgba: number[]): ArrayBuffer {
  const bytes = new Uint8Array(8 + rgba.length);
  const view = new DataView(bytes.buffer);
  view.setUint32(0, width, true);
  view.setUint32(4, height, true);
  bytes.set(rgba, 8);
  return bytes.buffer;
}

describe("decodeThumbnailBytes", () => {
  it("reads little-endian dimensions and the RGBA bytes after the header", () => {
    const image = decodeThumbnailBytes(payload(2, 1, [1, 2, 3, 4, 5, 6, 7, 8]));
    expect(image?.width).toBe(2);
    expect(image?.height).toBe(1);
    expect(Array.from(image?.rgba ?? [])).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
  });

  it("returns null for a short header, a size mismatch, or an empty image", () => {
    expect(decodeThumbnailBytes(new ArrayBuffer(4))).toBeNull();
    expect(decodeThumbnailBytes(payload(2, 1, [1, 2, 3, 4]))).toBeNull();
    expect(decodeThumbnailBytes(payload(0, 0, []))).toBeNull();
  });
});
