//! Opt-in frame timing for stroke latency (`SKETCH_TIMING=1`). Off by default: every call checks one cached flag and
//! returns. It never changes what is drawn. It works with `SKETCH_GPU` on or off, so both paths can be compared.
//!
//! Samples are kept per stroke and printed as one summary line when the stroke ends. Nothing is printed per event.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Samples kept per kind in one stroke. Old samples are dropped past this, so a long stroke cannot grow without bound.
const MAX_SAMPLES: usize = 20_000;

/// Kinds of sample. The ObjC side passes these numbers to `rust_timing_record`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Workspace (CPU paper and canvas) drawRect, ms.
    WorkspaceDraw = 0,
    /// Cursor overlay drawRect (tail preview and cursor), ms.
    OverlayDraw = 1,
    /// Mouse handler on the main thread, ms.
    Handler = 2,
    /// GPU canvas handoff: the main thread's present call (queues the request, never waits), ms.
    Present = 3,
    /// A present-or-tick frame that ran from the 8 ms idle timer. Counted only, value unused.
    IdleTick = 4,
    /// Time from the last input event's timestamp to the present that shows it, ms. GPU: the render thread's present
    /// call. CPU: completion of the CoreAnimation transaction that commits the workspace drawRect. Neither is scanout.
    InputToPresent = 5,
    /// GPU render thread: wait for a free drawable, ms. Separates display-paced waiting from work.
    Acquire = 6,
    /// GPU render thread: canvas draw encode, submit and present queueing, ms.
    Submit = 7,
    /// Age of the newest input event that the presented frame includes, taken when its draw is submitted (GPU) or when
    /// the workspace drawRect starts (CPU), ms. Compare with input_to_present to see how much of the lag is before draw.
    FrameInputAge = 8,
}

const KINDS: [(Kind, &str); 9] = [
    (Kind::WorkspaceDraw, "draw_ws"),
    (Kind::OverlayDraw, "draw_ov"),
    (Kind::Handler, "handler"),
    (Kind::Present, "present"),
    (Kind::IdleTick, "idle_tick"),
    (Kind::InputToPresent, "input_to_present"),
    (Kind::Acquire, "acquire"),
    (Kind::Submit, "submit"),
    (Kind::FrameInputAge, "frame_input_age"),
];

#[derive(Default)]
struct StrokeTiming {
    started: Option<Instant>,
    canvas: &'static str,
    engine: &'static str,
    smoothing: String,
    samples: Vec<Vec<f64>>,
}

static STROKE: Mutex<Option<StrokeTiming>> = Mutex::new(None);

/// True when `SKETCH_TIMING=1`. Read once per process.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("SKETCH_TIMING").is_ok_and(|value| value == "1"))
}

/// Median, 95th percentile and max of `values` (all zero when empty). Sorts a copy.
pub fn summarize(values: &[f64]) -> (f64, f64, f64) {
    if values.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let at = |fraction: f64| sorted[((sorted.len() - 1) as f64 * fraction).round() as usize];
    (at(0.5), at(0.95), *sorted.last().unwrap_or(&0.0))
}

/// Starts a stroke's timing. `canvas` is "gpu" or "cpu" (the display path). `smoothing` names the active stabilisers.
pub fn stroke_begin(canvas: &'static str, smoothing: String) {
    if !enabled() {
        return;
    }
    if let Ok(mut guard) = STROKE.lock() {
        *guard = Some(StrokeTiming {
            started: Some(Instant::now()),
            canvas,
            engine: "CPU paint",
            smoothing,
            samples: vec![Vec::new(); KINDS.len()],
        });
    }
}

/// Marks that this stroke's dabs were painted by the GPU engine. Stays "CPU paint" otherwise.
pub fn note_gpu_engine() {
    if !enabled() {
        return;
    }
    if let Ok(mut guard) = STROKE.lock() {
        if let Some(stroke) = guard.as_mut() {
            stroke.engine = "GPU paint";
        }
    }
}

/// Adds one sample of `kind` to the open stroke. Ignored when no stroke is open.
pub fn record(kind: Kind, value_ms: f64) {
    if !enabled() {
        return;
    }
    if let Ok(mut guard) = STROKE.lock() {
        if let Some(stroke) = guard.as_mut() {
            let bucket = &mut stroke.samples[kind as usize];
            if bucket.len() < MAX_SAMPLES {
                bucket.push(value_ms);
            }
        }
    }
}

/// Prints the stroke's summary line and closes it. One line per stroke.
pub fn stroke_end() {
    if !enabled() {
        return;
    }
    let Ok(mut guard) = STROKE.lock() else {
        return;
    };
    let Some(stroke) = guard.take() else {
        return;
    };
    let seconds = stroke.started.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
    let mut line = format!(
        "[timing] canvas={} engine={} smoothing={} dur={:.2}s",
        stroke.canvas, stroke.engine, stroke.smoothing, seconds
    );
    for (kind, name) in KINDS {
        let values = &stroke.samples[kind as usize];
        let (median, p95, max) = summarize(values);
        line.push_str(&format!(" | {name} n={} med={median:.2} p95={p95:.2} max={max:.2}", values.len()));
    }
    let presents = stroke.samples[Kind::Present as usize].len() as f64;
    let per_second = if seconds > 0.0 { presents / seconds } else { 0.0 };
    line.push_str(&format!(" | presents/s={per_second:.1}"));
    eprintln!("{line}");
}

/// Smoothing label for the stroke: which stabilisers are on in the engine config.
pub fn smoothing_label(moving_average: bool, pull_string: bool) -> String {
    match (moving_average, pull_string) {
        (false, false) => "none".into(),
        (true, false) => "moving-average".into(),
        (false, true) => "streamline".into(),
        (true, true) => "moving-average+streamline".into(),
    }
}

/// Native timing entry point. `kind` is a `Kind` number; unknown numbers are ignored.
#[unsafe(no_mangle)]
pub extern "C" fn rust_timing_record(kind: u8, value_ms: f64) {
    let kind = match kind {
        0 => Kind::WorkspaceDraw,
        1 => Kind::OverlayDraw,
        2 => Kind::Handler,
        3 => Kind::Present,
        4 => Kind::IdleTick,
        5 => Kind::InputToPresent,
        6 => Kind::Acquire,
        7 => Kind::Submit,
        8 => Kind::FrameInputAge,
        _ => return,
    };
    record(kind, value_ms);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_handles_empty_one_and_many() {
        assert_eq!(summarize(&[]), (0.0, 0.0, 0.0));
        assert_eq!(summarize(&[4.0]), (4.0, 4.0, 4.0));
        let (median, p95, max) = summarize(&[1.0, 2.0, 3.0, 4.0, 100.0]);
        assert_eq!(median, 3.0);
        assert_eq!(p95, 100.0);
        assert_eq!(max, 100.0);
    }

    #[test]
    fn summarize_ignores_input_order_and_negative_values_stay_negative() {
        let (median, _, max) = summarize(&[9.0, -1.0, 2.0]);
        assert_eq!(median, 2.0);
        assert_eq!(max, 9.0);
        assert_eq!(summarize(&[-3.0]), (-3.0, -3.0, -3.0));
    }

    #[test]
    fn smoothing_label_names_every_combination() {
        assert_eq!(smoothing_label(false, false), "none");
        assert_eq!(smoothing_label(true, false), "moving-average");
        assert_eq!(smoothing_label(false, true), "streamline");
        assert_eq!(smoothing_label(true, true), "moving-average+streamline");
    }

    #[test]
    fn unknown_native_kind_is_ignored() {
        rust_timing_record(99, 1.0);
        rust_timing_record(9, 1.0);
        rust_timing_record(0, -0.5);
    }
}
