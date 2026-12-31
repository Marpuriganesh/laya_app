import { describe, it, expect, vi } from "vitest";
import { handleStudioCloseShortcut } from "../studio_close_shortcut";
import { handleWindowKeyEvent, type WindowKeyEventLike } from "@/ui/hooks/useWindowKeyShortcuts";

function cmdW(): WindowKeyEventLike {
  return { key: "w", metaKey: true, ctrlKey: false, preventDefault: vi.fn() };
}

describe("Cmd+W in Brush Studio", () => {
  it("cancels an open studio (restoring the opening brush) instead of only closing it", () => {
    const cancel = vi.fn();
    const onClose = vi.fn();
    handleStudioCloseShortcut({ current: cancel }, onClose);

    expect(cancel).toHaveBeenCalledTimes(1);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("closes the studio when no cancel action is registered", () => {
    const onClose = vi.fn();
    handleStudioCloseShortcut({ current: null }, onClose);

    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("is consumed by the shortcut handler, so the webview default (closing the window) never runs", () => {
    const event = cmdW();
    const onClose = vi.fn();
    const handled = handleWindowKeyEvent(event, {
      onClose: () => handleStudioCloseShortcut({ current: null }, onClose),
    });

    expect(handled).toBe(true);
    expect(event.preventDefault).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
