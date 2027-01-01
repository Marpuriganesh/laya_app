import { describe, expect, it } from "vitest";
import { fittedPreviewWidth } from "@/ui/components/brush_library/preview_fit";

describe("fittedPreviewWidth", () => {
  it("keeps the wanted width when the row has room", () => {
    expect(fittedPreviewWidth(340, 500)).toBe(340);
  });

  it("shrinks to a narrow row instead of clipping", () => {
    expect(fittedPreviewWidth(340, 180.6)).toBe(180);
  });

  it("uses the wanted width before the row is measured, and never goes below zero", () => {
    expect(fittedPreviewWidth(340, 0)).toBe(340);
    expect(fittedPreviewWidth(340, -5)).toBe(340);
  });
});
