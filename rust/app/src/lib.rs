use tauri::Manager;

pub mod brush_commands;
pub mod brush_record;
pub mod brush_library;
pub mod initial_brush;
pub mod brush_preview;
pub mod preset_apply;
pub mod preset_commands;
pub mod preset_dto;
pub mod preset_import;
pub mod preset_store;
pub mod resources;
pub mod settings;
pub mod studio_assets;
pub mod studio_commands;
pub mod studio_images;
pub mod studio_preview;
pub mod studio_dto;
pub mod studio_edit;
pub mod studio_session;

use brush_commands::{
    rust_brush_clear, rust_brush_clear_dynamics, rust_brush_get_telemetry, rust_brush_load_preset, rust_brush_set_blend_mode, rust_brush_set_config, rust_brush_set_paint_blocked,
    rust_brush_set_dynamics_calculation_mode, rust_brush_set_dynamics_mapping, rust_brush_set_modal_open,
    rust_brush_set_moving_average_config, rust_brush_set_pan_active,
    rust_brush_set_pressure_lut, rust_brush_set_pull_string_config, rust_brush_set_spacing,
    rust_layer_add, rust_layer_add_vector, rust_layer_vector_erase_at,
    rust_layer_adjust_vector_line_width, rust_layer_clear_active, rust_layer_delete,
    rust_layer_duplicate, rust_layer_reorder, rust_layer_set_active,
    rust_layer_set_alpha_lock, rust_layer_set_clipped, rust_layer_add_mask,
    rust_layer_delete_mask, rust_layer_set_mask_enabled, rust_layer_set_mask_inverted,
    rust_layer_set_edit_target,
    rust_layer_set_blend_mode, rust_layer_set_opacity, rust_layer_set_visibility,
    rust_resource_register_pattern_grayscale, rust_resource_register_pattern_pat,
    rust_resource_register_pattern_rgba,
    rust_resource_register_tip_gbr, rust_resource_register_tip_mask,
    rust_resource_set_active_pattern, rust_resource_set_active_tip,
    rust_set_background_color, rust_set_background_visible,
    rust_set_document_size, rust_set_ui_blocking_rects, rust_set_workspace_theme,
    rust_update_artboard_rect, BrushEngineState,
};
use resources::{rust_resource_list, rust_resource_open_folder, rust_resource_read_file};
use preset_commands::{
    rust_preset_delete, rust_preset_import, rust_preset_import_bytes, rust_preset_list, rust_preset_overwrite, rust_preset_save_new,
};
use settings::{rust_settings_load, rust_settings_save};
use studio_commands::{rust_studio_open, rust_studio_pattern_files, rust_studio_pattern_image, rust_studio_revert, rust_studio_save, rust_studio_set, rust_studio_tip_files, rust_studio_tip_image};
use studio_preview::{rust_studio_stroke_preview, rust_studio_strip_preview};
use studio_session::StudioState;
use brush_library::{
    rust_brush_library_remove_bundle, rust_brush_library_set_collapsed, rust_brush_library_set_favourite, rust_brush_library_set_stabilizer,
    rust_brush_library_clear_stabilizer, rust_brush_library_state,
};
use brush_preview::rust_brush_preview;

#[tauri::command]
async fn detach_panel(
    app: tauri::AppHandle,
    label: String,
    title: String,
    panel_id: String,
    width: f64,
    height: f64,
    max_width: Option<f64>,
    max_height: Option<f64>,
) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        // If window already exists, bring it to front and focus
        if let Some(existing_window) = app.get_webview_window(&label) {
            let _ = existing_window.show();
            let _ = existing_window.unminimize();
            let _ = existing_window.set_focus();
            return Ok(());
        }

        let max_w = max_width.unwrap_or(width * 2.0);
        let max_h = max_height.unwrap_or(height * 2.0);

        let url = format!("/?detached={}", panel_id);
        let win_builder = tauri::WebviewWindowBuilder::new(
            &app,
            &label,
            tauri::WebviewUrl::App(url.into()),
        )
        .title(&title)
        .inner_size(width, height)
        .min_inner_size(240.0, 200.0)
        .max_inner_size(max_w, max_h)
        .resizable(true)
        .maximizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(true)
        .accept_first_mouse(true);

        win_builder.build().map_err(|e| e.to_string())?;
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (&app, &label, &title, &panel_id, width, height, max_width, max_height);
    }
    Ok(())
}

#[tauri::command]
async fn set_always_on_top(
    window: tauri::Window,
    always_on_top: bool,
) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        window.set_always_on_top(always_on_top).map_err(|e| e.to_string())?;
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (&window, always_on_top);
    }
    Ok(())
}

#[tauri::command]
async fn close_window(
    window: tauri::Window,
) -> Result<(), String> {
    let _ = window.destroy();
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(BrushEngineState::default())
        .manage(StudioState::default())
        .setup(|app| {
            #[cfg(target_os = "macos")]
            {
                if let Ok(menu) = tauri::menu::Menu::default(app.handle()) {
                    let _ = app.set_menu(menu);
                }
            }
            #[cfg(all(not(target_os = "macos"), not(any(target_os = "android", target_os = "ios"))))]
            {
                let _ = app.remove_menu();
            }

            // Ensure OS application resource directories exist and default assets are seeded
            let _ = resources::ensure_resource_directories(app.handle());

            // Attach High-Performance Native Canvas Overlay on macOS
            #[cfg(target_os = "macos")]
            {
                // In dev mode (unbundled binary), ensure dock icon displays official icon.png
                // In a bundled .app, set_native_app_dock_icon allows macOS LaunchServices
                // to natively manage icon.icns and apply macOS 15 styles (Clear/Glass, Tinted, Default).
                const ICON_BYTES: &[u8] = include_bytes!("../icons/icon.png");
                unsafe {
                    brush_commands::set_native_app_dock_icon(ICON_BYTES.as_ptr(), ICON_BYTES.len() as u32);
                }

                if let Some(main_window) = app.get_webview_window("main") {
                    if let (Ok(ns_win), Ok(ns_view)) = (main_window.ns_window(), main_window.ns_view()) {
                        unsafe {
                            brush_commands::setup_native_canvas_overlay(ns_win, ns_view);
                        }
                    }
                }
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            brush_record::rust_record_start,
            brush_record::rust_record_stop,
            brush_record::rust_record_status,
            brush_record::rust_record_list,
            brush_record::rust_record_delete,
            detach_panel,
            set_always_on_top,
            close_window,
            rust_brush_set_config,
            rust_brush_set_blend_mode,
            rust_brush_set_paint_blocked,
            rust_brush_set_pressure_lut,
            rust_brush_set_dynamics_mapping,
            rust_brush_set_dynamics_calculation_mode,
            rust_brush_clear_dynamics,
            rust_brush_set_moving_average_config,
            rust_brush_set_pull_string_config,
            rust_brush_set_spacing,
            rust_brush_set_modal_open,
            rust_brush_clear,
            rust_brush_get_telemetry,
            rust_brush_load_preset,
            rust_update_artboard_rect,
            rust_brush_set_pan_active,
            rust_set_document_size,
            rust_set_ui_blocking_rects,
            rust_set_workspace_theme,
            // Layer Commands
            rust_layer_add,
            rust_layer_add_vector,
            rust_layer_vector_erase_at,
            rust_layer_adjust_vector_line_width,
            rust_layer_delete,
            rust_layer_duplicate,
            rust_layer_set_active,
            rust_layer_set_opacity,
            rust_layer_set_blend_mode,
            rust_layer_set_visibility,
            rust_layer_set_alpha_lock,
            rust_layer_set_clipped,
            rust_layer_add_mask,
            rust_layer_delete_mask,
            rust_layer_set_mask_enabled,
            rust_layer_set_mask_inverted,
            rust_layer_set_edit_target,
            rust_layer_reorder,
            rust_layer_clear_active,
            rust_set_background_color,
            rust_set_background_visible,
            // Resource Commands
            rust_resource_register_tip_gbr,
            rust_resource_register_tip_mask,
            rust_resource_set_active_tip,
            rust_resource_register_pattern_pat,
            rust_resource_register_pattern_grayscale,
            rust_resource_register_pattern_rgba,
            rust_resource_set_active_pattern,
            rust_resource_list,
            rust_resource_read_file,
            rust_resource_open_folder,
            // Preset Commands
            rust_preset_list,
            rust_preset_overwrite,
            rust_preset_save_new,
            rust_preset_delete,
            rust_preset_import,
            rust_preset_import_bytes,
            // Brush Studio (read-only snapshot)
            rust_studio_open,
            rust_studio_set,
            rust_studio_revert,
            rust_studio_save,
            rust_studio_tip_image,
            rust_studio_pattern_image,
            rust_studio_tip_files,
            rust_studio_pattern_files,
            rust_studio_stroke_preview,
            rust_studio_strip_preview,
            // Brush Library Commands
            rust_brush_library_state,
            rust_brush_library_set_favourite,
            rust_brush_library_set_stabilizer,
            rust_brush_library_clear_stabilizer,
            rust_brush_library_set_collapsed,
            rust_brush_library_remove_bundle,
            rust_brush_preview,
            // Settings Commands
            rust_settings_load,
            rust_settings_save,
        ])
        .run(tauri::generate_context!())
        .expect("error while building tauri application");
}
