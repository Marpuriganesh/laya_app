import { describe, it, expect, beforeEach } from "vitest";
import {
  shouldClearActiveLayerOnKey,
  isCanvasKeyBlocked,
  type ClearLayerKeyEventLike,
} from "../useClearActiveLayerShortcut";
import { useDocumentStore } from "../useDocumentStore";

function keyEvent(overrides: Partial<ClearLayerKeyEventLike> = {}): ClearLayerKeyEventLike {
  return { key: "Backspace", ctrlKey: false, metaKey: false, altKey: false, target: null, ...overrides };
}

describe("shouldClearActiveLayerOnKey", () => {
  it("accepts Backspace (mac Delete) and Delete (mac Fn+Delete)", () => {
    expect(shouldClearActiveLayerOnKey(keyEvent({ key: "Backspace" }))).toBe(true);
    expect(shouldClearActiveLayerOnKey(keyEvent({ key: "Delete" }))).toBe(true);
  });

  it("ignores other keys", () => {
    expect(shouldClearActiveLayerOnKey(keyEvent({ key: "Enter" }))).toBe(false);
    expect(shouldClearActiveLayerOnKey(keyEvent({ key: "x" }))).toBe(false);
    expect(shouldClearActiveLayerOnKey(keyEvent({ key: "" }))).toBe(false);
  });

  it("ignores Cmd, Ctrl and Alt combinations", () => {
    expect(shouldClearActiveLayerOnKey(keyEvent({ metaKey: true }))).toBe(false);
    expect(shouldClearActiveLayerOnKey(keyEvent({ ctrlKey: true }))).toBe(false);
    expect(shouldClearActiveLayerOnKey(keyEvent({ altKey: true }))).toBe(false);
  });

  it("ignores keys typed into input, textarea, select and contenteditable", () => {
    const input = { tagName: "INPUT", isContentEditable: false } as unknown as EventTarget;
    const textarea = { tagName: "TEXTAREA", isContentEditable: false } as unknown as EventTarget;
    const select = { tagName: "SELECT", isContentEditable: false } as unknown as EventTarget;
    const editable = { tagName: "DIV", isContentEditable: true } as unknown as EventTarget;
    for (const target of [input, textarea, select, editable]) {
      expect(shouldClearActiveLayerOnKey(keyEvent({ target }))).toBe(false);
    }
  });

  it("accepts keys on a plain canvas or body target", () => {
    const body = { tagName: "BODY", isContentEditable: false } as unknown as EventTarget;
    expect(shouldClearActiveLayerOnKey(keyEvent({ target: body }))).toBe(true);
    expect(shouldClearActiveLayerOnKey(keyEvent({ target: null }))).toBe(true);
  });
});

describe("isCanvasKeyBlocked", () => {
  beforeEach(() => {
    useDocumentStore.setState({ activePopover: "none", isBrushStudioOpen: false });
  });

  it("is not blocked by default", () => {
    expect(isCanvasKeyBlocked()).toBe(false);
  });

  it("is blocked while the New Canvas modal is open", () => {
    useDocumentStore.setState({ activePopover: "newCanvas" });
    expect(isCanvasKeyBlocked()).toBe(true);
  });

  it("is blocked while Brush Studio is open", () => {
    useDocumentStore.setState({ isBrushStudioOpen: true });
    expect(isCanvasKeyBlocked()).toBe(true);
  });
});
