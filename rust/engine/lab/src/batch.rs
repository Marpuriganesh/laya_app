//! Replays every recording under a root folder, writes one `render.png` per take, and optionally
//! compares each render with a saved baseline folder of the same layout.
//!
//! Usage: `brush_lab --replay-all [ROOT] [--out DIR] [--baseline DIR]`. Defaults: `test-brushes/_recordings`
//! and `test-brushes/_replay`. Each take's output is `DIR/<take>/` (`render.png`, `replay_report.json`, and
//! `diff.png` when it differs from the baseline). A take that fails to replay is listed and makes the
//! whole run fail; it never hides the other takes.

use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use crate::replay::{PixelDiff, compare_pixels, run as replay_take};
use crate::report::write_rgba_png;

const DEFAULT_ROOT: &str = "test-brushes/_recordings";
const DEFAULT_OUT: &str = "test-brushes/_replay";
const RENDER_FILE: &str = "render.png";
const DIFF_FILE: &str = "diff.png";

#[derive(Debug, PartialEq)]
struct BatchArgs {
    root: PathBuf,
    out: PathBuf,
    baseline: Option<PathBuf>,
}

/// An RGBA8 image: width, height and pixels.
#[derive(Debug, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Entry point for `--replay-all`. `args` is everything after the flag.
pub fn run(args: &[String]) -> Result<String, String> {
    let parsed = parse_batch_args(args)?;
    let takes = recording_folders(&parsed.root)?;
    if takes.is_empty() {
        return Err(format!("no recordings (strokes.json folders) under {}", parsed.root.display()));
    }
    let mut lines = Vec::new();
    let mut failures = 0usize;
    for take in &takes {
        let name = take.file_name().unwrap_or_default().to_string_lossy().to_string();
        match replay_and_compare(take, &name, &parsed) {
            Ok((line, clean)) => {
                failures += usize::from(!clean);
                lines.push(line);
            }
            Err(error) => {
                failures += 1;
                lines.push(format!("{name}: FAILED {error}"));
            }
        }
    }
    let header = format!("replayed {} takes into {}", takes.len(), parsed.out.display());
    let text = std::iter::once(header).chain(lines).collect::<Vec<_>>().join("\n");
    if failures > 0 { Err(format!("{failures} take(s) failed or differ from baseline\n{text}")) } else { Ok(text) }
}

/// Replays one take, then compares its render with the baseline when one was given. Returns one summary
/// line and whether the take is clean (no baseline difference).
fn replay_and_compare(take: &Path, name: &str, parsed: &BatchArgs) -> Result<(String, bool), String> {
    let take_out = parsed.out.join(name);
    replay_take(&[take.display().to_string(), "--out".into(), take_out.display().to_string()])?;
    let Some(baseline_root) = &parsed.baseline else {
        return Ok((format!("{name}: ok"), true));
    };
    let baseline_render = baseline_root.join(name).join(RENDER_FILE);
    let current = read_rgba_png(&take_out.join(RENDER_FILE))?;
    let baseline = read_rgba_png(&baseline_render).map_err(|error| format!("(no baseline: {error})"))?;
    let diff = diff_images(&baseline, &current)?;
    if diff.differing_pixels > 0 {
        let pixels = diff_image_pixels(&baseline, &current);
        write_rgba_png(&take_out.join(DIFF_FILE), current.width, current.height, &pixels).map_err(|error| error.to_string())?;
    }
    let line = format!("{name}: {} differ, max channel diff {}", diff.differing_pixels, diff.max_abs_channel_diff);
    Ok((line, diff.differing_pixels == 0))
}

fn parse_batch_args(args: &[String]) -> Result<BatchArgs, String> {
    let mut root = PathBuf::from(DEFAULT_ROOT);
    let mut out = PathBuf::from(DEFAULT_OUT);
    let mut baseline = None;
    let mut rest = args.iter().peekable();
    if let Some(first) = rest.peek() {
        if !first.starts_with("--") {
            root = PathBuf::from(first);
            rest.next();
        }
    }
    while let Some(flag) = rest.next() {
        let value = rest.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--out" => out = PathBuf::from(value),
            "--baseline" => baseline = Some(PathBuf::from(value)),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(BatchArgs { root, out, baseline })
}

/// Sorted subfolders of `root` that hold a `strokes.json`. Sorting keeps the output order stable across runs.
fn recording_folders(root: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(root).map_err(|error| format!("cannot read {}: {error}", root.display()))?;
    let mut folders: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join("strokes.json").is_file())
        .collect();
    folders.sort();
    Ok(folders)
}

fn read_rgba_png(path: &Path) -> Result<Image, String> {
    let file = fs::File::open(path).map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    let mut reader = png::Decoder::new(BufReader::new(file)).read_info().map_err(|error| format!("{}: {error}", path.display()))?;
    let buffer_len = reader.output_buffer_size().ok_or("png is too large to read")?;
    let mut buffer = vec![0u8; buffer_len];
    let info = reader.next_frame(&mut buffer).map_err(|error| format!("{}: {error}", path.display()))?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err(format!("{} must be 8-bit RGBA", path.display()));
    }
    buffer.truncate(info.buffer_size());
    Ok(Image { width: info.width, height: info.height, pixels: buffer })
}

/// Counts differing pixels and the largest channel difference. Images must have the same width and height.
pub fn diff_images(baseline: &Image, current: &Image) -> Result<PixelDiff, String> {
    if (baseline.width, baseline.height) != (current.width, current.height) {
        return Err(format!("size {}x{} differs from baseline {}x{}", current.width, current.height, baseline.width, baseline.height));
    }
    compare_pixels(&current.pixels, &baseline.pixels)
}

/// Diff picture: differing pixels are red, the rest are the current render faded towards white so the
/// context stays visible.
pub fn diff_image_pixels(baseline: &Image, current: &Image) -> Vec<u8> {
    let mut out = Vec::with_capacity(current.pixels.len());
    for (now, before) in current.pixels.chunks_exact(4).zip(baseline.pixels.chunks_exact(4)) {
        if now == before {
            out.extend([255 - (255 - now[0]) / 4, 255 - (255 - now[1]) / 4, 255 - (255 - now[2]) / 4, 255]);
        } else {
            out.extend([255, 0, 0, 255]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, pixels: &[u8]) -> Image {
        Image { width, height, pixels: pixels.to_vec() }
    }

    #[test]
    fn empty_images_have_no_difference() {
        let diff = diff_images(&image(0, 0, &[]), &image(0, 0, &[])).unwrap();
        assert_eq!((diff.differing_pixels, diff.max_abs_channel_diff), (0, 0));
    }

    #[test]
    fn identical_images_have_no_difference() {
        let pixels = [9u8, 8, 7, 255];
        let diff = diff_images(&image(1, 1, &pixels), &image(1, 1, &pixels)).unwrap();
        assert_eq!((diff.differing_pixels, diff.max_abs_channel_diff), (0, 0));
    }

    #[test]
    fn one_changed_pixel_is_counted_with_its_max_channel_diff() {
        let baseline = image(2, 1, &[0, 0, 0, 255, 0, 0, 0, 255]);
        let current = image(2, 1, &[0, 0, 0, 255, 0, 40, 0, 255]);
        let diff = diff_images(&baseline, &current).unwrap();
        assert_eq!((diff.differing_pixels, diff.max_abs_channel_diff), (1, 40));
    }

    #[test]
    fn size_mismatch_is_an_error_even_with_equal_byte_counts() {
        let two_by_one = image(2, 1, &[0u8; 8]);
        let one_by_two = image(1, 2, &[0u8; 8]);
        assert!(diff_images(&two_by_one, &one_by_two).is_err());
        assert!(diff_images(&image(2, 2, &[0u8; 16]), &image(1, 1, &[0u8; 4])).is_err());
    }

    #[test]
    fn diff_image_marks_changed_pixels_red_and_fades_the_rest() {
        let baseline = image(2, 1, &[0, 0, 0, 255, 10, 10, 10, 255]);
        let current = image(2, 1, &[0, 0, 0, 255, 10, 200, 10, 255]);
        let pixels = diff_image_pixels(&baseline, &current);
        assert_eq!(&pixels[0..4], &[192, 192, 192, 255]);
        assert_eq!(&pixels[4..8], &[255, 0, 0, 255]);
    }

    #[test]
    fn batch_args_default_and_accept_root_and_baseline() {
        let defaults = parse_batch_args(&[]).unwrap();
        assert_eq!(defaults, BatchArgs { root: DEFAULT_ROOT.into(), out: DEFAULT_OUT.into(), baseline: None });
        let args: Vec<String> = ["/r", "--baseline", "/b", "--out", "/o"].iter().map(|s| s.to_string()).collect();
        assert_eq!(parse_batch_args(&args).unwrap(), BatchArgs { root: "/r".into(), out: "/o".into(), baseline: Some("/b".into()) });
        assert!(parse_batch_args(&["--baseline".to_string()]).is_err());
    }
}
