/**
 * Brush library folders, favourites and collapse state. The Rust side stores them in `brush_library.json`
 * (see src-tauri/src/brush_library.rs). Every change is sent to Rust and the state is replaced by the reply,
 * so this store never keeps a second copy that could drift.
 */

import { createStore } from "zustand/vanilla";
import type { StrokeSmoothingConfig } from "@/types/brush";

/** Wire shape of `LibraryFolder` (camelCase). */
export interface LibraryFolderWire {
  id: string;
  name: string;
  kind: "imported" | "bundle";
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
  /** Last failure from a library command, shown in the library notes. Null when none. */
  error: string | null;
  load(): Promise<void>;
  setFavourite(presetId: string, favourite: boolean): Promise<void>;
  setCollapsed(folderId: string, collapsed: boolean): Promise<void>;
  removeBundle(folderId: string): Promise<void>;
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
  return createStore<BrushLibraryState>()((set) => {
  /** Runs one library command. The reply replaces the state; a failure is kept as `error` and rethrown. */
  const run = async (command: string, args: Record<string, unknown>): Promise<void> => {
    try {
      const wire = (await invoke(command, args)) as BrushLibraryWire;
      set({ ...wire, loaded: true, error: null });
    } catch (err) {
      set({ error: messageOf(err) });
      throw err;
    }
  };

  return {
    ...EMPTY_LIBRARY,
    loaded: false,
    error: null,
    async load() {
      const wire = (await invoke("rust_brush_library_state", {})) as BrushLibraryWire;
      set({ ...wire, loaded: true });
    },
    async setFavourite(presetId, favourite) {
      await run("rust_brush_library_set_favourite", { id: presetId, favourite });
    },
    async setCollapsed(folderId, collapsed) {
      await run("rust_brush_library_set_collapsed", { folderId, collapsed });
    },
    async removeBundle(folderId) {
      await run("rust_brush_library_remove_bundle", { folderId });
    },
    async setStabilizer(presetId, stabilizer) {
      await run("rust_brush_library_set_stabilizer", { id: presetId, stabilizer });
    },
    async clearStabilizer(presetId) {
      await run("rust_brush_library_clear_stabilizer", { id: presetId });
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
  } catch (err) {
    console.warn("Brush library could not load:", err);
  }
}
