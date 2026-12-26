// Dev-only recorder commands (src-tauri/src/brush_record.rs). Rust owns the state; the UI only calls these.
import { invoke } from "@tauri-apps/api/core";

export interface RecordingSummary {
  id: string;
  started_ms: number;
  brush: string;
  stroke_count: number;
  /** Folder size in bytes. */
  bytes: number;
  /** Set when the take stopped itself at the 5 minute or 20 MB limit. */
  notice: string | null;
}

/** Human-readable size, e.g. "840 KB". */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export const brushRecordApi = {
  status: () => invoke<boolean>("rust_record_status"),
  list: () => invoke<RecordingSummary[]>("rust_record_list"),
  /** Starts a take. With `replaceId`, the old folder is removed only after the new take is saved on Stop. */
  start: (replaceId: string | null = null) => invoke<void>("rust_record_start", { replaceId }),
  /** Stops and writes the folder. Resolves to the folder path. */
  stop: () => invoke<string>("rust_record_stop"),
  remove: (id: string) => invoke<void>("rust_record_delete", { id }),
};
