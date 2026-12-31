use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fs;
use std::path::PathBuf;
use tauri::Manager;

/// How the native brush cursor is drawn. Stored as a snake_case name. Missing or unknown values read as `TipOutline`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorStyle {
    /// The brush tip's contour, turned by the dab rotation. Falls back to the circle when there is no outline.
    #[default]
    TipOutline,
    /// The plain circle at the brush diameter.
    Circle,
    /// A small crosshair with a dot at the nib, for precise placement.
    CrosshairDot,
}

impl CursorStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TipOutline => "tip_outline",
            Self::Circle => "circle",
            Self::CrosshairDot => "crosshair_dot",
        }
    }

    /// Unknown names read as the default style.
    pub fn from_name(name: &str) -> Self {
        match name {
            "circle" => Self::Circle,
            "crosshair_dot" => Self::CrosshairDot,
            _ => Self::TipOutline,
        }
    }
}

impl Serialize for CursorStyle {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CursorStyle {
    /// Any JSON value is accepted: a non-string or unknown name becomes the default instead of failing the whole file.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(value.as_str().map_or_else(CursorStyle::default, CursorStyle::from_name))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_preset")]
    pub last_brush_preset_id: String,
    #[serde(default = "default_size")]
    pub brush_size: f32,
    #[serde(default = "default_opacity")]
    pub brush_opacity: f32,
    #[serde(default = "default_color")]
    pub active_color: String,
    #[serde(default = "default_true")]
    pub moving_average_enabled: bool,
    #[serde(default = "default_window_ms")]
    pub moving_average_window_ms: f32,
    #[serde(default = "default_velocity_multiplier")]
    pub moving_average_velocity_multiplier: f32,
    #[serde(default = "default_false")]
    pub pull_string_enabled: bool,
    #[serde(default = "default_string_length")]
    pub pull_string_radius: f32,
    #[serde(default)]
    pub cursor_style: CursorStyle,
}

fn default_version() -> u32 { 1 }
fn default_theme() -> String { "dark".into() }
fn default_preset() -> String { "technical_pencil.kpp".into() }
fn default_size() -> f32 { 24.0 }
fn default_opacity() -> f32 { 1.0 }
fn default_color() -> String { "#18181b".into() }
fn default_true() -> bool { true }
fn default_false() -> bool { false }
fn default_window_ms() -> f32 { 100.0 }
fn default_velocity_multiplier() -> f32 { 1.5 }
fn default_string_length() -> f32 { 24.0 }

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            version: 1,
            theme: "dark".into(),
            last_brush_preset_id: "technical_pencil.kpp".into(),
            brush_size: 24.0,
            brush_opacity: 1.0,
            active_color: "#18181b".into(),
            moving_average_enabled: true,
            moving_average_window_ms: 100.0,
            moving_average_velocity_multiplier: 1.5,
            pull_string_enabled: false,
            pull_string_radius: 24.0,
            cursor_style: CursorStyle::default(),
        }
    }
}

pub fn get_settings_path(app: &tauri::AppHandle) -> PathBuf {
    let dir = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            PathBuf::from(home).join("Library/Application Support/com.sketch.dev")
        });
    let _ = fs::create_dir_all(&dir);
    dir.join("config.json")
}

pub fn read_settings_from_disk(app: &tauri::AppHandle) -> AppSettings {
    let path = get_settings_path(app);
    if path.exists() {
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(settings) = serde_json::from_str::<AppSettings>(&content) {
                return settings;
            }
        }
    }
    AppSettings::default()
}

pub fn write_settings_to_disk(app: &tauri::AppHandle, settings: &AppSettings) -> Result<(), String> {
    let path = get_settings_path(app);
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    let tmp_path = path.with_extension("tmp");
    fs::write(&tmp_path, json).map_err(|e| e.to_string())?;
    fs::rename(&tmp_path, &path).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn rust_settings_load(app: tauri::AppHandle) -> Result<AppSettings, String> {
    Ok(read_settings_from_disk(&app))
}

#[tauri::command]
pub async fn rust_settings_save(app: tauri::AppHandle, settings: AppSettings) -> Result<(), String> {
    write_settings_to_disk(&app, &settings)
}

#[tauri::command]
pub async fn rust_set_cursor_style(app: tauri::AppHandle, style: CursorStyle) -> Result<(), String> {
    let mut settings = read_settings_from_disk(&app);
    settings.cursor_style = style;
    write_settings_to_disk(&app, &settings)?;
    crate::tip_outline_overlay::set_cursor_style(style);
    #[cfg(target_os = "macos")]
    unsafe {
        // Full repaint, so the previous cursor shape is not left on the canvas.
        crate::brush_commands::trigger_native_overlay_repaint();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> AppSettings {
        serde_json::from_str(json).expect("settings parse")
    }

    #[test]
    fn missing_cursor_style_reads_as_tip_outline() {
        assert_eq!(parse("{}").cursor_style, CursorStyle::TipOutline);
    }

    #[test]
    fn unknown_or_non_string_cursor_style_reads_as_default() {
        for json in [r#"{"cursor_style":"hologram"}"#, r#"{"cursor_style":""}"#, r#"{"cursor_style":5}"#, r#"{"cursor_style":null}"#] {
            assert_eq!(parse(json).cursor_style, CursorStyle::TipOutline, "{json}");
        }
    }

    #[test]
    fn known_cursor_styles_round_trip_through_json() {
        for style in [CursorStyle::TipOutline, CursorStyle::Circle, CursorStyle::CrosshairDot] {
            let mut settings = AppSettings::default();
            settings.cursor_style = style;
            let json = serde_json::to_string(&settings).unwrap();
            assert_eq!(parse(&json).cursor_style, style);
        }
        assert_eq!(parse(r#"{"cursor_style":"circle"}"#).cursor_style, CursorStyle::Circle);
        assert_eq!(parse(r#"{"cursor_style":"crosshair_dot"}"#).cursor_style, CursorStyle::CrosshairDot);
    }

    #[test]
    fn default_settings_use_tip_outline() {
        assert_eq!(AppSettings::default().cursor_style, CursorStyle::TipOutline);
    }
}
