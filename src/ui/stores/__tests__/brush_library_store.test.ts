import { describe, expect, it, vi } from "vitest";
import { createBrushLibraryStore, type BrushLibraryWire } from "@/ui/stores/brush_library";

const WIRE: BrushLibraryWire = {
  folders: [{ id: "bundle-1", name: "Ink Pack", kind: "bundle" }],
  membership: { "Ink.kpp": "bundle-1" },
  favourites: ["Ink.kpp"],
  collapsed: ["basic"],
  shipped: ["studio_pen.kpp"],
  stabilizers: {},
};

describe("brush library store", () => {
  it("loads the library from Rust and marks it loaded", async () => {
    const invoke = vi.fn(async () => WIRE);
    const store = createBrushLibraryStore(invoke);
    expect(store.getState().loaded).toBe(false);
    await store.getState().load();
    expect(invoke).toHaveBeenCalledWith("rust_brush_library_state", {});
    expect(store.getState()).toMatchObject({ ...WIRE, loaded: true, error: null });
  });

  it("replaces the state with the reply of each change, and sends the right arguments", async () => {
    const invoke = vi.fn(async () => ({ ...WIRE, favourites: [] }));
    const store = createBrushLibraryStore(invoke);
    await store.getState().setFavourite("Ink.kpp", false);
    expect(invoke).toHaveBeenLastCalledWith("rust_brush_library_set_favourite", { id: "Ink.kpp", favourite: false });
    expect(store.getState().favourites).toEqual([]);

    await store.getState().setCollapsed("basic", true);
    expect(invoke).toHaveBeenLastCalledWith("rust_brush_library_set_collapsed", { folderId: "basic", collapsed: true });

    await store.getState().removeBundle("bundle-1");
    expect(invoke).toHaveBeenLastCalledWith("rust_brush_library_remove_bundle", { folderId: "bundle-1" });
  });

  it("keeps a failure as the error and rethrows it, leaving the last good state", async () => {
    const invoke = vi.fn(async (command: string) => {
      if (command === "rust_brush_library_state") return WIRE;
      throw new Error("disk is full");
    });
    const store = createBrushLibraryStore(invoke);
    await store.getState().load();
    await expect(store.getState().removeBundle("bundle-1")).rejects.toThrow("disk is full");
    expect(store.getState().error).toBe("disk is full");
    expect(store.getState().folders).toEqual(WIRE.folders);

    store.getState().setError(null);
    expect(store.getState().error).toBeNull();
  });
});
