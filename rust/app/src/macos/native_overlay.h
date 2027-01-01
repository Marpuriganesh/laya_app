#ifndef NATIVE_OVERLAY_H
#define NATIVE_OVERLAY_H

#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

// Exported by Rust (brush_commands.rs)
void rust_overlay_init(uint32_t width, uint32_t height);
void rust_record_pen_event(int32_t phase, float window_x, float window_y, float canvas_x, float canvas_y, float pressure_raw, float tilt_x, float tilt_y, double timestamp, float backing_scale);
void rust_overlay_begin_stroke(float x, float y, float pressure, double timestamp);
void rust_overlay_paint_event(float x, float y, float pressure, double timestamp);
void rust_overlay_end_stroke(void);
bool rust_overlay_begin_stroke_dirty(float x, float y, float pressure, double timestamp, int32_t* out_x, int32_t* out_y, int32_t* out_w, int32_t* out_h);
bool rust_overlay_begin_stroke_tilt_dirty(float x, float y, float pressure, double timestamp, float tilt_x, float tilt_y, int32_t* out_x, int32_t* out_y, int32_t* out_w, int32_t* out_h);
bool rust_overlay_paint_event_dirty(float x, float y, float pressure, double timestamp, int32_t* out_x, int32_t* out_y, int32_t* out_w, int32_t* out_h);
bool rust_overlay_paint_event_tilt_dirty(float x, float y, float pressure, double timestamp, float tilt_x, float tilt_y, int32_t* out_x, int32_t* out_y, int32_t* out_w, int32_t* out_h);
bool rust_overlay_end_stroke_dirty(int32_t* out_x, int32_t* out_y, int32_t* out_w, int32_t* out_h);
const uint8_t* rust_overlay_get_pixels(int32_t* out_width, int32_t* out_height);
bool rust_overlay_copy_display_rect(int32_t x, int32_t y, int32_t w, int32_t h, uint8_t* dst, size_t dst_len);
float rust_overlay_get_diameter(void);
bool rust_overlay_get_size_dynamics(void);
bool rust_overlay_get_smoothed_tip(float* out_x, float* out_y);
uint32_t rust_overlay_sync_tip_outline(float* out_radius);
uint32_t rust_overlay_copy_tip_outline(float* dst, uint32_t capacity);
float rust_overlay_get_dab_angle(void);
// Cursor style: 0 tip outline, 1 circle, 2 crosshair dot. Set from settings.
uint8_t rust_overlay_get_cursor_style(void);
const uint8_t* rust_overlay_get_tail_preview(int32_t* out_x, int32_t* out_y, int32_t* out_w, int32_t* out_h);
const uint8_t* rust_overlay_get_last_tail_preview(int32_t* out_x, int32_t* out_y, int32_t* out_w, int32_t* out_h);
void rust_overlay_get_brush_color(uint8_t* out_rgba);

// Exported by Rust, GPU canvas. Only called when SKETCH_GPU=1. Field order and types match GpuFrameState in gpu_canvas.rs.
typedef struct {
    float view_width_pt;
    float view_height_pt;
    float px_per_pt;
    float artboard_x_pt;
    float artboard_y_pt;
    float artboard_w_pt;
    float artboard_h_pt;
    uint8_t dark;
    uint8_t cursor_visible;
    float cursor_x_pt;
    float cursor_y_pt;
    float cursor_ring_radius_pt;
    float cursor_pt_per_canvas_px;
    float dab_angle;
    uint8_t cursor_style;
    double input_age_ms;
} GpuFrameState;

bool rust_gpu_canvas_start(void *ns_view, float width_pt, float height_pt, float scale);
bool rust_gpu_canvas_present(const GpuFrameState *state);
// Canvas size without settling pending GPU readbacks (safe per event on the GPU path).
void rust_overlay_get_canvas_size(int32_t *out_width, int32_t *out_height);
void rust_timing_record(uint8_t kind, double value_ms);
void rust_gpu_canvas_disable(void);
bool rust_gpu_stroke_frame(void);
bool rust_gpu_stroke_needs_frame(void);
void rust_gpu_stroke_abandon(void);
bool rust_overlay_gpu_upload(int32_t x, int32_t y, int32_t w, int32_t h);

// Exported by Objective-C (native_overlay.m)
void setup_native_canvas_overlay(void *ns_window_ptr, void *ns_view_ptr);
void attach_gpu_canvas_spike(void);
void set_native_overlay_modal_open(bool is_open);
void set_native_overlay_pan_active(bool is_panning);
void update_canvas_artboard_rect(float x, float y, float width, float height);
void trigger_native_overlay_repaint(void);
void set_ui_blocking_rects(const float *rects, uint32_t count);
void set_workspace_theme(bool is_dark);
void set_native_app_dock_icon(const uint8_t *bytes, uint32_t length);

#ifdef __cplusplus
}
#endif

#endif // NATIVE_OVERLAY_H
