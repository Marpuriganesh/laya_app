use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::Manager;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceItemDto {
    pub id: String,
    pub name: String,
    pub file_name: String,
    pub path: String,
    pub resource_type: String, // "brushes", "patterns", "presets"
    pub file_size_bytes: u64,
}

pub fn get_resources_root(app: &tauri::AppHandle) -> PathBuf {
    let app_dir = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            PathBuf::from(home).join("Library/Application Support/com.sketch.dev")
        });
    app_dir.join("resources")
}

pub fn ensure_resource_directories(app: &tauri::AppHandle) -> Result<(), String> {
    let root = get_resources_root(app);
    let subdirs = ["brushes", "patterns", "presets"];
    for sub in &subdirs {
        let dir = root.join(sub);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        // Seed bundled defaults only into an empty folder. Hidden `.deleted` and
        // `.history` folders count as entries, so deleted presets stay deleted.
        if is_empty_dir(&dir) {
            seed_default_assets(app, sub, &dir);
        }
    }

    Ok(())
}

fn is_empty_dir(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
}

/// Copies the bundled `resources/<name>` folder into `dest_dir`. The first source
/// folder that exists is used; if none does, nothing is seeded.
fn seed_default_assets(app: &tauri::AppHandle, name: &str, dest_dir: &Path) {
    let candidates = [
        PathBuf::from(format!("resources/{name}")),
        PathBuf::from(format!("../../resources/{name}")),
        app.path()
            .resource_dir()
            .map(|p| p.join("resources").join(name))
            .unwrap_or_default(),
    ];

    for src_dir in &candidates {
        if src_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(src_dir) {
                for entry in entries.flatten() {
                    let dest = dest_dir.join(entry.file_name());
                    let _ = fs::copy(entry.path(), dest);
                }
                return;
            }
        }
    }
}

#[tauri::command]
pub async fn rust_resource_list(
    app: tauri::AppHandle,
    resource_type: String,
) -> Result<Vec<ResourceItemDto>, String> {
    ensure_resource_directories(&app)?;
    let root = get_resources_root(&app);
    let target_dir = root.join(&resource_type);

    if !target_dir.exists() {
        return Ok(Vec::new());
    }

    let mut items = Vec::new();
    let entries = fs::read_dir(&target_dir).map_err(|e| e.to_string())?;

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();

            // Filter hidden files
            if file_name.starts_with('.') {
                continue;
            }

            let file_size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| file_name.clone());

            let name = stem.replace('_', " ");
            let id = format!("{}:{}", resource_type, stem);

            items.push(ResourceItemDto {
                id,
                name,
                file_name,
                path: path.to_string_lossy().to_string(),
                resource_type: resource_type.clone(),
                file_size_bytes,
            });
        }
    }

    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(items)
}

#[tauri::command]
pub async fn rust_resource_read_file(path: String) -> Result<Vec<u8>, String> {
    fs::read(&path).map_err(|e| format!("Failed to read file '{}': {}", path, e))
}

#[tauri::command]
pub async fn rust_resource_open_folder(
    app: tauri::AppHandle,
    resource_type: String,
) -> Result<(), String> {
    ensure_resource_directories(&app)?;
    let root = get_resources_root(&app);
    let target_dir = root.join(&resource_type);

    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg(&target_dir)
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer")
            .arg(&target_dir)
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open")
            .arg(&target_dir)
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = target_dir;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use sketch_core::brush::kpp::{KppDocument, KppSettings, OptionKind, TipShape};

    // Read at compile time, so the test checks the committed files themselves.
    const STUDIO_PEN: &[u8] = include_bytes!("../../../resources/presets/studio_pen.kpp");
    const TECHNICAL_PENCIL: &[u8] = include_bytes!("../../../resources/presets/technical_pencil.kpp");
    const CALLIGRAPHY_PEN: &[u8] = include_bytes!("../../../resources/presets/calligraphy_pen.kpp");
    const SOFT_AIRBRUSH: &[u8] = include_bytes!("../../../resources/presets/soft_airbrush.kpp");

    const LINEAR: [(f32, f32); 2] = [(0.0, 0.0), (1.0, 1.0)];

    fn load(bytes: &[u8]) -> KppSettings {
        KppDocument::parse(bytes).expect("preset parses").settings().expect("settings read")
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
    }

    /// Checks the auto-brush tip and spacing. Krita fade is `1 - softness`.
    fn assert_tip(settings: &KppSettings, diameter: f32, ratio: f32, angle: f32, spacing: f32, softness: f32) {
        let tip = settings.tip.as_ref().expect("tip present");
        let TipShape::Auto { diameter: actual_diameter, ratio: actual_ratio, hfade, vfade, .. } = tip.shape else {
            panic!("expected an auto brush tip, got {:?}", tip.shape);
        };
        assert_close(actual_diameter, diameter);
        assert_close(actual_ratio, ratio);
        assert_close(hfade, 1.0 - softness);
        assert_close(vfade, 1.0 - softness);
        assert_close(tip.spacing, spacing);
        assert_close(tip.angle, angle);
    }

    /// Checks one dynamics option: its checkbox, base strength and the pressure curve.
    fn assert_option(settings: &KppSettings, kind: OptionKind, checked: bool, strength: f32, curve: &[(f32, f32)]) {
        let option = settings.option(kind).unwrap_or_else(|| panic!("{kind:?} present"));
        assert_eq!(option.checked, checked, "{kind:?} checkbox");
        assert_close(option.strength, strength);
        assert_eq!(option.sensors.len(), 1, "{kind:?} sensor count");
        assert_eq!(option.sensors[0].id, "pressure");
        assert_eq!(option.sensors[0].curve.len(), curve.len(), "{kind:?} curve points");
        for (actual, expected) in option.sensors[0].curve.iter().zip(curve) {
            assert_close(actual.input, expected.0);
            assert_close(actual.output, expected.1);
        }
    }

    fn assert_identity(settings: &KppSettings, name: &str, airbrush: bool, tags: &str, mode: &str) {
        assert_eq!(settings.name, name);
        assert_eq!(settings.paintop_id, "paintbrush");
        assert_eq!(settings.airbrush, airbrush);
        assert_eq!(settings.laya_tags.as_deref(), Some(tags));
        let smoothing: serde_json::Value =
            serde_json::from_str(settings.laya_smoothing.as_deref().expect("smoothing present"))
                .expect("smoothing is JSON");
        assert_eq!(smoothing["mode"], mode);
    }

    #[test]
    fn studio_pen_matches_its_definition() {
        let settings = load(STUDIO_PEN);
        assert_identity(&settings, "Studio Pen", false, "Inking,Default", "movingAverage");
        assert_tip(&settings, 24.0, 1.0, 0.0, 0.12, 0.15);
        assert_option(&settings, OptionKind::Size, true, 1.0, &[(0.0, 0.15), (1.0, 1.0)]);
        // Opacity and Flow have no checkbox in Krita (always on), so their checked flag is true.
        assert_option(&settings, OptionKind::Opacity, true, 1.0, &LINEAR);
        assert_option(&settings, OptionKind::Flow, true, 1.0, &LINEAR);
    }

    #[test]
    fn technical_pencil_matches_its_definition() {
        let settings = load(TECHNICAL_PENCIL);
        assert_identity(&settings, "Technical Pencil", false, "Pencils", "movingAverage");
        assert_tip(&settings, 8.0, 1.0, 0.0, 0.08, 0.30);
        assert_option(&settings, OptionKind::Size, true, 1.0, &[(0.0, 0.3), (1.0, 1.0)]);
        assert_option(&settings, OptionKind::Opacity, true, 0.85, &[(0.0, 0.2), (1.0, 1.0)]);
        assert_option(&settings, OptionKind::Flow, true, 0.9, &LINEAR);
    }

    #[test]
    fn calligraphy_pen_matches_its_definition() {
        let settings = load(CALLIGRAPHY_PEN);
        assert_identity(&settings, "Calligraphy Pen", false, "Inking", "streamline");
        assert_tip(&settings, 28.0, 0.6, 0.785, 0.08, 0.10);
        assert_option(&settings, OptionKind::Size, true, 1.0, &[(0.0, 0.1), (1.0, 1.0)]);
        assert_option(&settings, OptionKind::Opacity, true, 1.0, &LINEAR);
        assert_option(&settings, OptionKind::Flow, true, 1.0, &LINEAR);
    }

    #[test]
    fn soft_airbrush_matches_its_definition() {
        let settings = load(SOFT_AIRBRUSH);
        assert_identity(&settings, "Soft Airbrush", true, "Airbrush", "none");
        assert_tip(&settings, 64.0, 1.0, 0.0, 0.08, 0.85);
        assert_option(&settings, OptionKind::Size, false, 1.0, &LINEAR);
        assert_option(&settings, OptionKind::Opacity, true, 0.70, &[(0.0, 0.1), (1.0, 1.0)]);
        assert_option(&settings, OptionKind::Flow, true, 0.60, &LINEAR);
    }
}
