//! `brush_lab`: paints a Krita `.kpp` brush along a stroke file and writes a PNG and a JSON report.
//!
//! Uses the app's own path: `load_brush_from_files`, then `PixelBrushEngine` begin / paint / finish on a
//! `CompositeStack`. Run from the repo root so the default `resources/` folders resolve.

mod args;
mod batch;
mod paint;
mod recording;
mod replay;
mod report;
mod stroke_file;

use std::fs;
use std::process::ExitCode;

use sketch_core::brush::preset_files::load_brush_from_files;
use sketch_core::BrushConfig;

use crate::args::{parse_args, Args};
use crate::paint::paint;
use crate::report::{build_report, summary, write_render_png, write_report_json};
use crate::stroke_file::parse_stroke_file;

fn main() -> ExitCode {
    match run(std::env::args().skip(1)) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("brush_lab: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs one brush on one stroke and returns the stdout summary.
fn run<I: IntoIterator<Item = String>>(raw_args: I) -> Result<String, String> {
    let raw_args: Vec<String> = raw_args.into_iter().collect();
    if raw_args.first().map(String::as_str) == Some("--replay") {
        return replay::run(&raw_args[1..]);
    }
    if raw_args.first().map(String::as_str) == Some("--replay-all") {
        return batch::run(&raw_args[1..]);
    }
    let args = parse_args(raw_args)?;
    let stroke = read_stroke(&args)?;
    let base = BrushConfig::native_app_default();
    let loaded = load_brush_from_files(&args.brush, &args.brushes, &args.patterns, &base)
        .map_err(|error| format!("cannot load {}: {error}", args.brush.display()))?;
    let outcome = paint(&loaded, &stroke);
    fs::create_dir_all(&args.out).map_err(|error| format!("cannot create {}: {error}", args.out.display()))?;
    let render_path = args.out.join("render.png");
    write_render_png(&render_path, &outcome).map_err(|error| format!("cannot write {}: {error}", render_path.display()))?;
    let report = build_report(&args.brush, &loaded, &stroke, &outcome);
    write_report_json(&args.out.join("report.json"), &report)?;
    Ok(format!("{}\nwrote {}", summary(&report, &outcome), args.out.display()))
}

/// Reads and validates the stroke file. This runs before the brush is touched, so bad input fails fast.
fn read_stroke(args: &Args) -> Result<stroke_file::StrokeFile, String> {
    let text = fs::read_to_string(&args.stroke).map_err(|error| format!("cannot read {}: {error}", args.stroke.display()))?;
    parse_stroke_file(&text).map_err(|error| format!("{}: {error}", args.stroke.display()))
}
