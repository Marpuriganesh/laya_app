/**
 * Brush import flow. Picked files are sent as bytes, dropped files as paths. Both go to the Rust importer,
 * which copies them into the app folders (never overwriting). The library then reloads from disk and
 * selects the first imported brush. Warnings and the native loader's notes go to `brushNoticeStore`.
 */

import { createStore } from "zustand/vanilla";

/** Wire shape of `ImportReport` (camelCase, see src-tauri/src/preset_import.rs). */
interface ImportedFileWire {
  kind: "preset" | "brush" | "pattern";
  fileName: string;
}

export interface ImportReportWire {
  added: ImportedFileWire[];
  skipped: ImportedFileWire[];
  warnings: { source: string; message: string }[];
}

/** What the native loader said about the brush that was just picked. */
export interface BrushLoadNotice {
  presetId: string;
  engineSupported: boolean;
  ignored: string[];
}

export interface BrushNoticeState {
  importWarnings: string[];
  loadNotice: BrushLoadNotice | null;
  setImportWarnings(lines: string[]): void;
  setLoadNotice(notice: BrushLoadNotice | null): void;
}

export const brushNoticeStore = createStore<BrushNoticeState>()((set) => ({
  importWarnings: [],
  loadNotice: null,
  setImportWarnings: (lines) => set({ importWarnings: lines }),
  setLoadNotice: (notice) => set({ loadNotice: notice }),
}));

/** ABR import is parked. The file is named in a warning and nothing is written. */
const ABR_MESSAGE = "ABR import is not supported yet, so this file was not imported.";

/** Files the importer accepts. Dropped files with other names are ignored. */
const BRUSH_FILE_PATTERN = /\.(kpp|bundle|abr)$/i;

export function isBrushFileName(name: string): boolean {
  return BRUSH_FILE_PATTERN.test(name);
}

/** One file to import. `run` is only called for files that are not ABR. */
interface ImportSource {
  name: string;
  run: () => Promise<ImportReportWire>;
}

/** Calls a Tauri command. Imported lazily so the module also loads outside Tauri. */
async function invokeCommand<T>(command: string, args: Record<string, unknown>): Promise<T> {
  const { invoke } = await import("@tauri-apps/api/core");
  return (await invoke(command, args)) as T;
}

/** The first imported preset (new file first, then an identical file already there), or null. */
export function firstImportedPresetId(reports: readonly ImportReportWire[]): string | null {
  for (const key of ["added", "skipped"] as const) {
    for (const report of reports) {
      const found = report[key].find((file) => file.kind === "preset");
      if (found) return found.fileName;
    }
  }
  return null;
}

async function importSources(
  sources: readonly ImportSource[],
  reloadLibrary: (selectId: string) => Promise<void>,
): Promise<void> {
  const warnings: string[] = [];
  const reports: ImportReportWire[] = [];
  for (const source of sources) {
    if (source.name.toLowerCase().endsWith(".abr")) {
      warnings.push(`${source.name}: ${ABR_MESSAGE}`);
      continue;
    }
    try {
      const report = await source.run();
      reports.push(report);
      warnings.push(...report.warnings.map((warning) => `${warning.source}: ${warning.message}`));
    } catch (err) {
      warnings.push(`${source.name}: ${String(err)}`);
    }
  }
  const selectId = firstImportedPresetId(reports);
  if (selectId !== null) {
    try {
      await reloadLibrary(selectId);
    } catch (err) {
      warnings.push(`Library could not reload: ${String(err)}`);
    }
  }
  brushNoticeStore.getState().setImportWarnings(warnings);
}

/** Imports files the webview picked. Their bytes are sent; the webview has no path for them. */
export function importBrushFiles(
  files: readonly File[],
  reloadLibrary: (selectId: string) => Promise<void>,
): Promise<void> {
  const sources = files.map((file): ImportSource => ({
    name: file.name,
    run: async () =>
      invokeCommand<ImportReportWire>("rust_preset_import_bytes", {
        fileName: file.name,
        bytes: Array.from(new Uint8Array(await file.arrayBuffer())),
      }),
  }));
  return importSources(sources, reloadLibrary);
}

/** Imports files dropped onto the window. Each path is read by the Rust side. */
export function importBrushPaths(
  paths: readonly string[],
  reloadLibrary: (selectId: string) => Promise<void>,
): Promise<void> {
  const sources = paths.map((path): ImportSource => ({
    name: path.split(/[/\\]/).pop() ?? path,
    run: () => invokeCommand<ImportReportWire>("rust_preset_import", { path }),
  }));
  return importSources(sources, reloadLibrary);
}
