import { describe, expect, it, vi } from "vitest";
import { DRAG_START_PX, folderIdAt, hasPassedDragThreshold } from "@/ui/components/brush_library/brush_drag";

/** A document stub whose `elementFromPoint` returns the given element. */
function docReturning(element: unknown): Document {
  return { elementFromPoint: vi.fn(() => element) } as unknown as Document;
}

describe("folderIdAt", () => {
  it("returns the folder id of the drop target under the pointer", () => {
    const folderRow = { closest: vi.fn(() => ({ getAttribute: () => "user-2" })) };
    expect(folderIdAt(10, 20, docReturning(folderRow))).toBe("user-2");
  });

  it("returns null when nothing droppable is under the pointer, or nothing is there", () => {
    expect(folderIdAt(0, 0, docReturning({ closest: () => null }))).toBeNull();
    expect(folderIdAt(0, 0, docReturning(null))).toBeNull();
  });
});

describe("hasPassedDragThreshold", () => {
  it("does not start a drag for a small movement, so clicks still select", () => {
    expect(hasPassedDragThreshold(0, 0, DRAG_START_PX - 1, 0)).toBe(false);
    expect(hasPassedDragThreshold(0, 0, 0, DRAG_START_PX)).toBe(true);
  });
});
