import { useCallback, useEffect, useState, type FC } from "react";
import { Circle, RotateCcw, Square, Trash2 } from "lucide-react";
import { brushRecordApi, formatBytes, type RecordingSummary } from "@/engine/brush/brush_record_api";

type PendingAction = { id: string; action: "delete" | "rerecord" } | null;

/** Dev-only Record/Stop and recording list, shown inside the brush debug panel. */
export const BrushRecordControls: FC = () => {
  const [recording, setRecording] = useState(false);
  const [recordings, setRecordings] = useState<RecordingSummary[]>([]);
  const [pending, setPending] = useState<PendingAction>(null);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setRecording(await brushRecordApi.status());
      setRecordings(await brushRecordApi.list());
    } catch (cause) {
      setError(String(cause));
    }
  }, []);

  useEffect(() => {
    if (import.meta.env.DEV) void refresh();
  }, [refresh]);

  const run = async (action: () => Promise<unknown>) => {
    setError(null);
    setPending(null);
    try {
      await action();
    } catch (cause) {
      setError(String(cause));
    }
    await refresh();
  };

  if (!import.meta.env.DEV) return null;

  return (
    <div className="flex flex-col gap-1.5 rounded-lg border border-zinc-200/80 dark:border-white/5 p-2" data-native-ui="brush-record">
      <div className="flex items-center justify-between">
        <span className="font-medium text-zinc-700 dark:text-zinc-300">Recorder</span>
        {recording ? (
          <button type="button" onClick={() => run(brushRecordApi.stop)} className="flex items-center gap-1 px-2 py-0.5 rounded bg-red-500/20 text-red-600 dark:text-red-400 cursor-pointer">
            <Square className="w-3 h-3" aria-hidden />
            <span>Stop</span>
          </button>
        ) : (
          <button type="button" onClick={() => run(() => brushRecordApi.start())} className="flex items-center gap-1 px-2 py-0.5 rounded text-zinc-700 dark:text-zinc-200 hover:bg-zinc-200 dark:hover:bg-zinc-800 cursor-pointer">
            <Circle className="w-3 h-3 text-red-500" aria-hidden />
            <span>Record</span>
          </button>
        )}
      </div>
      {error && <div role="alert" className="text-red-600 dark:text-red-400 break-words">{error}</div>}
      <ul className="flex flex-col gap-1 max-h-40 overflow-y-auto">
        {recordings.map((item) => (
          <li key={item.id} className="flex flex-col gap-1 rounded px-1.5 py-1 bg-zinc-100 dark:bg-zinc-800/60">
            <div className="flex items-center justify-between gap-2 font-mono text-[10px]">
              <span className="truncate">{new Date(item.started_ms).toLocaleString()}</span>
              <span className="truncate">{item.brush || "unknown brush"}</span>
              <span>{item.stroke_count} strokes, {formatBytes(item.bytes)}</span>
            </div>
            {item.notice && <div className="text-amber-600 dark:text-amber-400 break-words">{item.notice}</div>}
            {pending?.id === item.id ? (
              <div className="flex items-center gap-2">
                <span>{pending.action === "delete" ? "Delete this recording?" : "Replace with a new take?"}</span>
                <button type="button" onClick={() => run(() => (pending.action === "delete" ? brushRecordApi.remove(item.id) : brushRecordApi.start(item.id)))} className="px-1.5 rounded bg-zinc-300 dark:bg-zinc-700 cursor-pointer">Yes</button>
                <button type="button" onClick={() => setPending(null)} className="px-1.5 rounded cursor-pointer">No</button>
              </div>
            ) : (
              <div className="flex items-center gap-1">
                <button type="button" aria-label="Re-record" title="Re-record: replace this take (old one kept until Stop)" onClick={() => setPending({ id: item.id, action: "rerecord" })} disabled={recording} className="p-1 rounded hover:bg-zinc-200 dark:hover:bg-zinc-700 cursor-pointer disabled:opacity-40">
                  <RotateCcw className="w-3 h-3" aria-hidden />
                </button>
                <button type="button" aria-label="Delete recording" title="Delete this recording" onClick={() => setPending({ id: item.id, action: "delete" })} className="p-1 rounded hover:bg-zinc-200 dark:hover:bg-zinc-700 cursor-pointer">
                  <Trash2 className="w-3 h-3" aria-hidden />
                </button>
              </div>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
};
