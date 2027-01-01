// @vitest-environment jsdom
import { describe, it, expect, afterEach, beforeAll, vi } from "vitest";
import { render, screen, fireEvent, cleanup } from "@testing-library/react";
import { SidebarRail } from "../SidebarRail";

afterEach(cleanup);

// jsdom has no pointer capture; RailSlider calls it on pointerdown.
beforeAll(() => {
  Element.prototype.setPointerCapture = vi.fn();
  Element.prototype.releasePointerCapture = vi.fn();
  Element.prototype.hasPointerCapture = vi.fn(() => false);
});

function renderRail() {
  const onBrushSizeChange = vi.fn();
  render(
    <SidebarRail
      brushSize={12}
      brushOpacity={0.5}
      onBrushSizeChange={onBrushSizeChange}
      onBrushOpacityChange={vi.fn()}
      onUndo={vi.fn()}
      onRedo={vi.fn()}
      onModifierClick={vi.fn()}
    />
  );
  return { onBrushSizeChange };
}

/** fireEvent returns false when the handler called preventDefault (focus is cancelled). */
function pointerMouseDown(element: Element): boolean {
  return fireEvent.mouseDown(element);
}

describe("SidebarRail pointer focus", () => {
  it("cancels the mouse focus step on rail buttons and sliders", () => {
    renderRail();
    expect(pointerMouseDown(screen.getByRole("slider", { name: "Brush Size" }))).toBe(false);
    expect(pointerMouseDown(screen.getByRole("slider", { name: "Brush Opacity" }))).toBe(false);
    expect(pointerMouseDown(screen.getByLabelText("Undo"))).toBe(false);
    expect(pointerMouseDown(screen.getByLabelText("Redo"))).toBe(false);
    expect(pointerMouseDown(screen.getByLabelText("Menu / Modifier Button"))).toBe(false);
  });

  it("cancels the mouse focus step on popout -/+ buttons", () => {
    const { onBrushSizeChange } = renderRail();
    fireEvent.pointerDown(screen.getByRole("slider", { name: "Brush Size" }));
    const increment = screen.getByLabelText("Increase brush size");
    expect(pointerMouseDown(increment)).toBe(false);
    fireEvent.click(increment);
    expect(onBrushSizeChange).toHaveBeenCalled();
  });

  it("keeps sliders reachable by Tab", () => {
    renderRail();
    expect(screen.getByRole("slider", { name: "Brush Size" }).getAttribute("tabindex")).toBe("0");
    expect(screen.getByRole("slider", { name: "Brush Opacity" }).getAttribute("tabindex")).toBe("0");
  });
});
