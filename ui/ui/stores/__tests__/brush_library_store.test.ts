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

    const deleted = { name: "Ink Pack-2024-05-01", label: "Ink Pack", brushCount: 1, deletedDate: "2024-05-01" };
    invoke.mockImplementationOnce(async () => ({ library: { ...WIRE, folders: [] }, deleted }) as never);
    await store.getState().deleteFolder("bundle-1");
    expect(invoke).toHaveBeenLastCalledWith("rust_brush_library_delete_folder", { folderId: "bundle-1" });
    expect(store.getState().folders).toEqual([]);
    expect(store.getState().deleted).toEqual([deleted]);
  });

  it("keeps a failure as the error and rethrows it, leaving the last good state", async () => {
    const invoke = vi.fn(async (command: string) => {
      if (command === "rust_brush_library_state") return WIRE;
      throw new Error("disk is full");
    });
    const store = createBrushLibraryStore(invoke);
    await store.getState().load();
    await expect(store.getState().deleteFolder("bundle-1")).rejects.toThrow("disk is full");
    expect(store.getState().error).toBe("disk is full");
    expect(store.getState().folders).toEqual(WIRE.folders);

    store.getState().setError(null);
    expect(store.getState().error).toBeNull();
  });

  it("returns the id of a new folder and sends the parent", async () => {
    const invoke = vi.fn(async (command: string) => {
      if (command === "rust_brush_library_create_folder") {
        return { ...WIRE, folders: [...WIRE.folders, { id: "user-1", name: "Inks", kind: "user" }] };
      }
      return WIRE;
    });
    const store = createBrushLibraryStore(invoke);
    await store.getState().load();
    const id = await store.getState().createFolder("Inks", null);
    expect(invoke).toHaveBeenLastCalledWith("rust_brush_library_create_folder", { name: "Inks", parentId: null });
    expect(id).toBe("user-1");
  });

  it("returns the new brush id from a new-brush reply and moves brushes into folders", async () => {
    const invoke = vi.fn(async (command: string) => {
      if (command === "rust_brush_library_new_brush") return { presetId: "new_brush.kpp", library: WIRE };
      return WIRE;
    });
    const store = createBrushLibraryStore(invoke);
    expect(await store.getState().newBrush("bundle-1")).toBe("new_brush.kpp");
    expect(invoke).toHaveBeenLastCalledWith("rust_brush_library_new_brush", { folderId: "bundle-1" });
    await store.getState().moveBrush("Ink.kpp", "bundle-1");
    expect(invoke).toHaveBeenLastCalledWith("rust_brush_library_move_brush", { id: "Ink.kpp", folderId: "bundle-1" });
  });

  it("restores a deleted entry and drops it from the list", async () => {
    const entry = { name: "Ink Pack-2024-05-01", label: "Ink Pack", brushCount: 1, deletedDate: "2024-05-01" };
    const invoke = vi.fn(async (command: string) => {
      if (command === "rust_brush_library_deleted_list") return [entry];
      return WIRE;
    });
    const store = createBrushLibraryStore(invoke);
    await store.getState().loadDeleted();
    expect(store.getState().deleted).toEqual([entry]);
    await store.getState().restoreDeleted(entry.name);
    expect(invoke).toHaveBeenLastCalledWith("rust_brush_library_restore_deleted", { name: entry.name });
    expect(store.getState().deleted).toEqual([]);
  });
});
