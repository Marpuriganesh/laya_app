// @vitest-environment jsdom
import { useEffect } from "react";
import { describe, it, expect, afterEach, vi } from "vitest";
import { render, act, cleanup } from "@testing-library/react";
import { useDraggableWindow, type UseDraggableWindowResult } from "../useDraggableWindow";

// jsdom has no layout: element heights come from a stub, and ResizeObserver is a manual trigger.
const observerState: { height: number; callback: (() => void) | null } = { height: 520, callback: null };

class FakeResizeObserver {
  constructor(callback: () => void) {
    observerState.callback = callback;
  }
  observe() {}
  disconnect() {
    observerState.callback = null;
  }
  unobserve() {}
}

/** Simulates the browser delivering a height change to the observed panel. */
function setRenderedHeight(height: number) {
  observerState.height = height;
  act(() => {
    observerState.callback?.();
  });
}

function Harness({
  windowHeight,
  onResult,
}: {
  windowHeight: number;
  onResult: (result: UseDraggableWindowResult) => void;
}) {
  const { windowRef, windowStyle, ...rest } = useDraggableWindow({
    initialOffset: { x: 0, y: 0 },
    windowWidth: 320,
    windowHeight,
    margin: 16,
    anchorRight: 16,
  });
  const result: UseDraggableWindowResult = { windowRef, windowStyle, ...rest };
  useEffect(() => {
    onResult(result);
  });
  return <div ref={windowRef} data-testid="panel" style={windowStyle} />;
}

const VIEWPORT_HEIGHT = 900;
const NAVBAR = 64;
const MARGIN = 16;

function translateY(element: HTMLElement): number {
  return parseFloat(element.style.translate.split(" ")[1]);
}

describe("useDraggableWindow DOM: bottom flush across panel height changes", () => {
  afterEach(() => {
    cleanup();
    observerState.callback = null;
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  const resultHolder: { value: UseDraggableWindowResult | null } = { value: null };
  const setPositionOf = (position: { x: number; y: number }) =>
    act(() => resultHolder.value!.setPosition(position));

  const captureResult = (result: UseDraggableWindowResult) => {
    resultHolder.value = result;
  };

  function mount(initialHeight: number) {
    vi.stubGlobal("ResizeObserver", FakeResizeObserver);
    vi.stubGlobal("innerHeight", VIEWPORT_HEIGHT);
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(() => observerState.height);
    observerState.height = initialHeight;
    const view = render(<Harness windowHeight={initialHeight} onResult={captureResult} />);
    return view.getByTestId("panel");
  }

  it("grows upward when the rendered panel gets taller while flush to bottom", () => {
    const panel = mount(520);
    // Initial measurement from the observer, then snap flush to the bottom (what pointer-up does).
    setRenderedHeight(520);
    setPositionOf({ x: 0, y: VIEWPORT_HEIGHT - NAVBAR - 520 - MARGIN });
    expect(translateY(panel)).toBe(VIEWPORT_HEIGHT - NAVBAR - 520 - MARGIN);

    setRenderedHeight(562);

    expect(translateY(panel)).toBe(VIEWPORT_HEIGHT - NAVBAR - 562 - MARGIN);
    expect(NAVBAR + 562 + translateY(panel)).toBe(VIEWPORT_HEIGHT - MARGIN);
  });

  it("returns to the flush-bottom position when the growth is turned off", () => {
    const panel = mount(520);
    setRenderedHeight(520);
    setPositionOf({ x: 0, y: VIEWPORT_HEIGHT - NAVBAR - 520 - MARGIN });

    setRenderedHeight(562);
    setRenderedHeight(520);

    expect(translateY(panel)).toBe(VIEWPORT_HEIGHT - NAVBAR - 520 - MARGIN);
  });

  it("does not move a panel that was dragged away from the bottom", () => {
    const panel = mount(520);
    setRenderedHeight(520);
    setPositionOf({ x: 0, y: 100 });

    setRenderedHeight(562);

    expect(translateY(panel)).toBe(100);
  });
});
