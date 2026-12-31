import { describe, expect, it } from "vitest";
import { INSPECTOR_SCROLL_CLASS } from "@/ui/components/BrushSettingsPopover";

const classes = INSPECTOR_SCROLL_CLASS.split(/\s+/);

describe("Brush Studio inspector scroll container", () => {
  it("scrolls vertically and hides the horizontal overflow", () => {
    expect(classes).toContain("overflow-y-scroll");
    expect(classes).toContain("overflow-x-hidden");
  });

  it("is a block container, so pages overflow and scroll instead of shrinking", () => {
    expect(classes).not.toContain("flex");
    expect(classes).not.toContain("flex-col");
  });

  it("shows a pen-draggable scrollbar and keeps the column bounded in the row layout", () => {
    expect(classes).toContain("studio-scrollbar");
    expect(classes).not.toContain("no-scrollbar");
    expect(classes).toContain("min-h-0");
    expect(classes).toContain("shrink-0");
  });
});
