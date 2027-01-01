//! Sweep of the brush-level GPU eligibility check (`check_supported`) over every `.kpp` preset the app can load.
//!
//! Each preset goes through the real loader (`load_brush_from_files`, the same call the app makes), then
//! `check_supported` on the loaded config. Read only: nothing is written except the list at `/tmp/laya_gpu_sweep.txt`.
//! A source folder that is absent is skipped. Needs no GPU device.
//!
//! Run: `cargo run --manifest-path rust/engine/gpu/Cargo.toml --example gpu_preset_sweep`

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use sketch_core::brush::preset_files::load_brush_from_files;
use sketch_core::BrushConfig;
use sketch_gpu::check_supported;

const OUTPUT: &str = "/tmp/laya_gpu_sweep.txt";

fn main() {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let sources = [
        ("app-resources", home.join("Library/Application Support/com.laya.app/resources")),
        ("repo-resources", repo.join("resources")),
        ("test-brushes", repo.join("test-brushes")),
    ];
    let base = BrushConfig::native_app_default();
    let mut eligible = Vec::new();
    let mut refused: Vec<(String, String)> = Vec::new();
    for (label, root) in sources {
        if !root.is_dir() {
            println!("skipped {label}: {} not found", root.display());
            continue;
        }
        let mut kpps = Vec::new();
        collect_kpp(&root, &mut kpps);
        kpps.sort();
        println!("{label}: {} presets", kpps.len());
        for kpp in kpps {
            let name = format!("{label}: {}", kpp.strip_prefix(&root).unwrap_or(&kpp).display());
            match evaluate(&kpp, &base) {
                Ok(()) => eligible.push(name),
                Err(reason) => refused.push((name, reason)),
            }
        }
    }
    write_report(&eligible, &refused);
    println!("eligible {}, refused {} (list written to {OUTPUT})", eligible.len(), refused.len());
}

/// Loads one preset the way the app does and runs the eligibility check. A load error, a panic in the loader, an
/// unsupported engine or a `check_supported` refusal all come back as the reason.
fn evaluate(kpp: &Path, base: &BrushConfig) -> Result<(), String> {
    let (brushes_dir, patterns_dir) = asset_dirs(kpp);
    let loaded = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_brush_from_files(kpp, &brushes_dir, &patterns_dir, base))) {
        Err(_) => return Err("loader panicked".into()),
        Ok(Err(error)) => return Err(format!("load error: {error}")),
        Ok(Ok(loaded)) => loaded,
    };
    if !loaded.engine_supported {
        return Err("loader: engine not supported".into());
    }
    check_supported(&loaded.config)
}

/// Presets sit in `<root>/presets` or `<bundle>/paintoppresets`, with `brushes` and `patterns` beside that folder.
/// Any other folder is its own root (the top level of `test-brushes`).
fn asset_dirs(kpp: &Path) -> (PathBuf, PathBuf) {
    let folder = kpp.parent().unwrap_or(Path::new("."));
    let root = match folder.file_name().and_then(|name| name.to_str()) {
        Some("presets") | Some("paintoppresets") => folder.parent().unwrap_or(folder),
        _ => folder,
    };
    (root.join("brushes"), root.join("patterns"))
}

/// Every `.kpp` under `dir`, recursively. Unreadable folders are skipped, and so are hidden ones: the app keeps deleted
/// presets in `presets/.deleted`, which are not brushes the user can pick.
fn collect_kpp(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if is_hidden(&path) {
            continue;
        }
        if path.is_dir() {
            collect_kpp(&path, out);
        } else if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("kpp")) {
            out.push(path);
        }
    }
}

/// Writes counts by reason, then the eligible names, then the refused names with their reasons.
fn write_report(eligible: &[String], refused: &[(String, String)]) {
    let mut by_reason: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, reason) in refused {
        *by_reason.entry(reason.as_str()).or_default() += 1;
    }
    let mut text = format!("# GPU brush eligibility sweep (check_supported). eligible {}, refused {}\n\n## refused by reason\n", eligible.len(), refused.len());
    for (reason, count) in &by_reason {
        text.push_str(&format!("{count:5}  {reason}\n"));
    }
    text.push_str("\n## eligible\n");
    for name in eligible {
        text.push_str(&format!("{name}\n"));
    }
    text.push_str("\n## refused\n");
    for (name, reason) in refused {
        text.push_str(&format!("{name}  [{reason}]\n"));
    }
    if let Err(error) = fs::write(OUTPUT, text) {
        eprintln!("could not write {OUTPUT}: {error}");
    }
}

fn is_hidden(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with('.'))
}
