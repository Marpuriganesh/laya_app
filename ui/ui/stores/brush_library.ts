/**
 * Brush library folders, favourites, collapse state and "Recently deleted". The Rust side stores them in
 * `brush_library.json` (see rust/app/src/brush_library.rs and brush_library_delete.rs). Every change is sent to Rust
 * and the state is replaced by the reply, so this store never keeps a second copy that could drift.
 */

import { createStore } from "zustand/vanilla";
import type { StrokeSmoothingConfig } from "@/types/brush";

/** Wire shape of `LibraryFolder` (camelCase). `parent` is the top-level user folder of a subfolder. */
export interface LibraryFolderWire {
  id: string;
  name: string;
  kind: "imported" | "bundle" | "user";
  parent?: string;
  /** Bundle folders: the Krita tags of the bundle's brushes. Each one is a read-only subfolder. */
  tags?: string[];
  /** Bundle folders: the tags of each brush in the bundle, by preset id. */
  brushTags?: Record<string, string[]>;
}

/** Wire shape of `DeletedEntryDto`: one folder or bundle in "Recently deleted". `name` is its entry folder. */
export interface DeletedEntryWire {
  name: string;
  label: string;
  brushCount: number;
  deletedDate: string;
}

/** Wire shape of `LibraryDto`. */
export interface BrushLibraryWire {
  folders: LibraryFolderWire[];
  membership: Record<string, string>;
  favourites: string[];
  collapsed: string[];
  shipped: string[];
  /** Stabilizer per preset id, as the webview's `StrokeSmoothingConfig`. */
  stabilizers: Record<string, StrokeSmoothingConfig>;
}

export interface BrushLibraryState extends BrushLibraryWire {
  /** False until the first successful load. */
  loaded: boolean;
  /** Folders and bundles in "Recently deleted", newest first. */
  deleted: DeletedEntryWire[];
  /** Last failure from a library command, shown in the library notes. Null when none. */
  error: string | null;
  load(): Promise<void>;
  setFavourite(presetId: string, favourite: boolean): Promise<void>;
  setCollapsed(folderId: string, collapsed: boolean): Promise<void>;
  /** Creates a top-level folder (parentId null) or a subfolder. Resolves with the new folder id. */
  createFolder(name: string, parentId: string | null): Promise<string>;
  renameFolder(folderId: string, name: string): Promise<void>;
  /** Moves the folder, its subfolders and their brushes to Recently deleted. */
  deleteFolder(folderId: string): Promise<void>;
  /** Moves a brush into a user folder. */
  moveBrush(presetId: string, folderId: string): Promise<void>;
  /** Makes a brush from the default brush in a user folder (null: My Brushes). Resolves with the new preset id. */
  newBrush(folderId: string | null): Promise<string>;
  loadDeleted(): Promise<void>;
  restoreDeleted(name: string): Promise<void>;
  setStabilizer(presetId: string, stabilizer: StrokeSmoothingConfig): Promise<void>;
  clearStabilizer(presetId: string): Promise<void>;
  setError(message: string | null): void;
}

const EMPTY_LIBRARY: BrushLibraryWire = {
  folders: [],
  membership: {},
  favourites: [],
  collapsed: [],
  shipped: [],
  stabilizers: {},
};

export type LibraryInvokeFn = (command: string, args: Record<string, unknown>) => Promise<unknown>;

/** Calls a Tauri command. Imported lazily so the module also loads outside Tauri. */
async function invokeTauri(command: string, args: Record<string, unknown>): Promise<unknown> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke(command, args);
}

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** The library store, talking to the Rust commands through `invoke`. */
export function createBrushLibraryStore(invoke: LibraryInvokeFn) {
  return createStore<BrushLibraryState>()((set, get) => {
    /**
     * Runs one command. `apply` gets the reply and returns the library state to store (a library reply is
     * the state itself; a folder or brush reply carries `library`). A failure is kept as `error` and rethrown.
     */
    const call = async <T,>(command: string, args: Record<string, unknown>, apply: (reply: T) => Partial<BrushLibraryState>): Promise<T> => {
      try {
        const reply = (await invoke(command, args)) as T;
        set({ ...apply(reply), loaded: true, error: null });
        return reply;
      } catch (err) {
        set({ error: messageOf(err) });
        throw err;
      }
    };

    const libraryOf = (reply: unknown): Partial<BrushLibraryState> => {
      const wire = (reply as { library?: BrushLibraryWire }).library ?? (reply as BrushLibraryWire);
      return { ...wire };
    };

    return {
      ...EMPTY_LIBRARY,
      loaded: false,
      deleted: [],
      error: null,
      async load() {
        const wire = (await invoke("rust_brush_library_state", {})) as BrushLibraryWire;
        set({ ...wire, loaded: true });
      },
      async setFavourite(presetId, favourite) {
        await call("rust_brush_library_set_favourite", { id: presetId, favourite }, libraryOf);
      },
      async setCollapsed(folderId, collapsed) {
        await call("rust_brush_library_set_collapsed", { folderId, collapsed }, libraryOf);
      },
      async createFolder(name, parentId) {
        const before = new Set(get().folders.map((folder) => folder.id));
        await call("rust_brush_library_create_folder", { name, parentId }, libraryOf);
        return get().folders.find((folder) => !before.has(folder.id))?.id ?? "";
      },
      async renameFolder(folderId, name) {
        await call("rust_brush_library_rename_folder", { folderId, name }, libraryOf);
      },
      async deleteFolder(folderId) {
        const reply = await call<{ library: BrushLibraryWire; deleted: DeletedEntryWire }>("rust_brush_library_delete_folder", { folderId }, libraryOf);
        set({ deleted: [reply.deleted, ...get().deleted.filter((entry) => entry.name !== reply.deleted.name)] });
      },
      async moveBrush(presetId, folderId) {
        await call("rust_brush_library_move_brush", { id: presetId, folderId }, libraryOf);
      },
      async newBrush(folderId) {
        const reply = await call<{ presetId: string; library: BrushLibraryWire }>("rust_brush_library_new_brush", { folderId }, libraryOf);
        return reply.presetId;
      },
      async loadDeleted() {
        const deleted = (await invoke("rust_brush_library_deleted_list", {})) as DeletedEntryWire[];
        set({ deleted });
      },
      async restoreDeleted(name) {
        await call("rust_brush_library_restore_deleted", { name }, libraryOf);
        set({ deleted: get().deleted.filter((entry) => entry.name !== name) });
      },
      async setStabilizer(presetId, stabilizer) {
        await call("rust_brush_library_set_stabilizer", { id: presetId, stabilizer }, libraryOf);
      },
      async clearStabilizer(presetId) {
        await call("rust_brush_library_clear_stabilizer", { id: presetId }, libraryOf);
      },
      setError(message) {
        set({ error: message });
      },
    };
  });
}

export const brushLibraryStore = createBrushLibraryStore(invokeTauri);

/** Background load of the library. A failure is logged only; the library then shows every brush under My Brushes. */
export async function loadBrushLibrary(): Promise<void> {
  try {
    await brushLibraryStore.getState().load();
    await brushLibraryStore.getState().loadDeleted();
  } catch (err) {
    console.warn("Brush library could not load:", err);
  }
}
