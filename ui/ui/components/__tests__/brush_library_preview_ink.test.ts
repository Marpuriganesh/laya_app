import { describe, expect, it } from "vitest";
import { previewInkClass } from "@/ui/components/BrushLibraryPreview";

describe("previewInkClass", () => {
  it("inverts dark ink to white on the accent row in both themes", () => {
    const classes = previewInkClass(true).split(" ");
    expect(classes).toContain("invert");
    expect(classes).not.toContain("dark:invert-0");
    expect(previewInkClass(true)).not.toMatch(/dark:/);
  });

  it("keeps dark ink on normal rows in light theme and inverts only in dark theme", () => {
    expect(previewInkClass(false)).toBe("dark:invert");
    expect(previewInkClass(false)).not.toBe("invert");
  });
});
