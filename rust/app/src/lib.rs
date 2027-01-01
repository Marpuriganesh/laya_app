use tauri::Manager;

pub mod brush_commands;
pub mod brush_record;
pub mod brush_replay;
pub mod frame_timing;
#[cfg(target_os = "macos")]
pub mod gpu_canvas;
#[cfg(target_os = "macos")]
pub mod gpu_stroke;
pub mod brush_library;
pub mod brush_library_delete;
pub mod layer_thumbnails;
pub mod initial_brush;
pub mod brush_preview;
pub mod preset_apply;
pub mod preset_commands;
pub mod preset_dto;
pub mod preset_import;
pub mod preset_store;
pub mod resources;
pub mod settings;
pub mod tip_outline_overlay;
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
use settings::{rust_set_cursor_style, rust_settings_load, rust_settings_save};
use studio_commands::{rust_studio_open, rust_studio_pattern_files, rust_studio_pattern_image, rust_studio_revert, rust_studio_save, rust_studio_set, rust_studio_tip_files, rust_studio_tip_image};
use studio_preview::{rust_studio_stroke_preview, rust_studio_strip_preview};
use studio_session::StudioState;
use brush_library::{
    rust_brush_library_clear_stabilizer, rust_brush_library_create_folder, rust_brush_library_move_brush, rust_brush_library_new_brush,
    rust_brush_library_rename_folder, rust_brush_library_set_collapsed, rust_brush_library_set_favourite, rust_brush_library_set_stabilizer,
    rust_brush_library_state,
};
use brush_library_delete::{
    rust_brush_library_delete_folder, rust_brush_library_deleted_list, rust_brush_library_restore_deleted,
};
use brush_preview::rust_brush_preview;

/// macOS menu bar: the default menu without "Close Window". Cmd+W is a menu accelerator, so the
/// menu would close the main window before the webview sees the key. The Brush Studio owns Cmd+W.
#[cfg(target_os = "macos")]
fn build_app_menu(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, PredefinedMenuItem, Submenu};
    let app_menu = Submenu::with_items(
        app,
        app.package_info().name.clone(),
        true,
        &[
            &PredefinedMenuItem::about(app, None, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::services(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, None)?,
            &PredefinedMenuItem::hide_others(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::quit(app, None)?,
        ],
    )?;
    let edit_menu = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;
    let window_menu = Submenu::with_items(
        app,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(app, None)?,
            &PredefinedMenuItem::maximize(app, None)?,
        ],
    )?;
    Menu::with_items(app, &[&app_menu, &edit_menu, &window_menu])
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(BrushEngineState::default())
        .manage(StudioState::default())
        .setup(|app| {
            #[cfg(target_os = "macos")]
            {
                if let Ok(menu) = build_app_menu(app.handle()) {
                    let _ = app.set_menu(menu);
                }
            }
            #[cfg(all(not(target_os = "macos"), not(any(target_os = "android", target_os = "ios"))))]
            {
                let _ = app.remove_menu();
            }

            // Ensure OS application resource directories exist and default assets are seeded
            let _ = resources::ensure_resource_directories(app.handle());

            // The saved cursor style applies before the overlay first draws.
            tip_outline_overlay::set_cursor_style(settings::read_settings_from_disk(app.handle()).cursor_style);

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
                            // Off unless SKETCH_GPU=1: no Metal view and no wgpu instance otherwise.
                            if gpu_canvas::requested() {
                                brush_commands::attach_gpu_canvas_spike();
                            }
                        }
                    }
                }
                // Dev only: SKETCH_REPLAY=<recording> replays a pen take through the live path after startup.
                brush_replay::spawn_from_env();
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            brush_record::rust_record_start,
            brush_record::rust_record_stop,
            brush_record::rust_record_status,
            brush_record::rust_record_list,
            brush_record::rust_record_delete,
            rust_brush_set_config,
            rust_set_cursor_style,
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
            rust_brush_library_create_folder,
            rust_brush_library_rename_folder,
            rust_brush_library_move_brush,
            rust_brush_library_new_brush,
            rust_brush_library_delete_folder,
            rust_brush_library_deleted_list,
            rust_brush_library_restore_deleted,
            rust_brush_preview,
            layer_thumbnails::rust_layer_thumbnail,
            layer_thumbnails::rust_layer_thumbnail_revisions,
            // Settings Commands
            rust_settings_load,
            rust_settings_save,
        ])
        .run(tauri::generate_context!())
        .expect("error while building tauri application");
}
