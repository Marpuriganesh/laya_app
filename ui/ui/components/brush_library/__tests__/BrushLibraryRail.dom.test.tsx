// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { BrushLibraryRail, type BrushLibraryRailProps } from "@/ui/components/brush_library/BrushLibraryRail";
import type { LibraryGroup, RailRow } from "@/ui/stores/brush_library_groups";

vi.mock("@/ui/hooks/useNativeUiRectsSync", () => ({ triggerNativeUiRectsSync: vi.fn() }));

const group = (id: string, name: string, kind: LibraryGroup["kind"]): LibraryGroup => ({ id, name, kind, parentId: null, presets: [] });
const bundle = group("bundle-1", "Ink Set", "bundle");
const rows: RailRow[] = [
  { group: group("basic", "Basic", "basic"), depth: 0 },
  { group: bundle, depth: 0 },
];

/** Runs the hold timers inside act, so the menu state update is flushed. */
const advance = (ms: number) => act(() => {
  vi.advanceTimersByTime(ms);
});

/** A native pointer event with the fields the rail reads. jsdom has no PointerEvent. */
function pointer(type: string, target: Element, init: { pointerType: string; clientX?: number; clientY?: number }) {
  const event = new Event(type, { bubbles: true, cancelable: true });
  Object.assign(event, { clientX: 0, clientY: 0, ...init });
  fireEvent(target, event);
}

function renderRail(overrides: Partial<BrushLibraryRailProps> = {}) {
  const onRequestDelete = vi.fn();
  render(
    <BrushLibraryRail
      rows={rows}
      collapsed={[]}
      selectedId={null}
      disabled={false}
      dragOverFolderId={null}
      deletedCount={0}
      onSelect={vi.fn()}
      onToggleCollapsed={vi.fn()}
      onCreateFolder={vi.fn()}
      onRenameFolder={vi.fn()}
      onRequestDelete={onRequestDelete}
      {...overrides}
    />,
  );
  const row = screen.getByRole("button", { name: "Ink Set" }).parentElement as HTMLElement;
  return { onRequestDelete, row };
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  cleanup();
});

describe("BrushLibraryRail folder actions", () => {
  it("shows a visible actions button only on bundle and user folders", () => {
    renderRail();
    const actions = screen.getByRole("button", { name: "Folder actions for Ink Set" });
    expect(actions.className).not.toContain("opacity-0");
    expect(screen.queryByRole("button", { name: "Folder actions for Basic" })).toBeNull();
  });

  it("the actions button opens a menu whose Delete asks for the bundle", () => {
    const { onRequestDelete } = renderRail();
    fireEvent.click(screen.getByRole("button", { name: "Folder actions for Ink Set" }));
    const menu = screen.getByRole("menu", { name: "Actions for Ink Set" });
    fireEvent.click(screen.getByRole("menuitem", { name: "Delete" }));
    expect(onRequestDelete).toHaveBeenCalledWith(expect.objectContaining({ id: "bundle-1" }));
    expect(menu.isConnected).toBe(false);
  });

  it("a pen press held still opens the menu", () => {
    renderRail();
    const row = screen.getByRole("button", { name: "Ink Set" }).parentElement as HTMLElement;
    pointer("pointerdown", row, { pointerType: "pen", clientX: 40, clientY: 50 });
    advance(500);
    expect(screen.getByRole("menu", { name: "Actions for Ink Set" })).toBeTruthy();
  });

  it("a touch press opens the menu, and a release before the hold time does not", () => {
    renderRail();
    const row = screen.getByRole("button", { name: "Ink Set" }).parentElement as HTMLElement;
    pointer("pointerdown", row, { pointerType: "touch" });
    advance(300);
    pointer("pointerup", row, { pointerType: "touch" });
    advance(500);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("a pen press that moves more than 8 px is a drag, not a long press", () => {
    renderRail();
    const row = screen.getByRole("button", { name: "Ink Set" }).parentElement as HTMLElement;
    pointer("pointerdown", row, { pointerType: "pen", clientX: 10, clientY: 10 });
    pointer("pointermove", row, { pointerType: "pen", clientX: 30, clientY: 10 });
    advance(500);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("a mouse press held down does not open the menu (right click and the button do)", () => {
    renderRail();
    const row = screen.getByRole("button", { name: "Ink Set" }).parentElement as HTMLElement;
    pointer("pointerdown", row, { pointerType: "mouse" });
    advance(800);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("a long press on a folder without actions does nothing", () => {
    renderRail();
    const row = screen.getByRole("button", { name: "Basic" }).parentElement as HTMLElement;
    pointer("pointerdown", row, { pointerType: "pen" });
    advance(800);
    expect(screen.queryByRole("menu")).toBeNull();
  });
});
