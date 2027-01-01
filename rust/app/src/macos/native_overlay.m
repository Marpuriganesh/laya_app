#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#import <string.h>
#import <stdio.h>
#import <stdlib.h>
#import "native_overlay.h"
#import "ui_blocking_rects.h"

#define MAX_UI_BLOCKING_RECTS 1024

static BOOL g_modal_open = NO;
static BOOL g_pan_active = NO;
static float g_last_pressure = 0.0f;
static float g_last_tilt_x = 0.0f;
static float g_last_tilt_y = 0.0f;
static float g_cursor_x = -100.0f;
static float g_cursor_y = -100.0f;
static BOOL g_is_drawing = NO;
// Artboard-space rect of the release-tail preview last computed, so its old pixels can be invalidated.
static NSRect g_tail_preview_rect = { { 0, 0 }, { 0, 0 } };
// Set when the last tail was drawn outside the dirty clip, so the next redraw repaints it from the cached preview.
static BOOL g_tail_redraw_pending = NO;

static NSRect g_artboard_rect = { { 0, 0 }, { 0, 0 } };
// Web-space rects [left, top, width, height] from React. Converted to Cocoa y at hit-test time (see ui_blocking_rects.h).
static float g_ui_blocking_rects[MAX_UI_BLOCKING_RECTS][4];
static uint32_t g_ui_blocking_count = 0;
static BOOL g_is_dark_theme = YES;
// Brush cursor outline, built in Rust. The path is in canvas px, y up, relative to the dab centre. Rebuilt only when
// Rust's generation changes (brush, size, ratio or softness), never per pen event.
static uint32_t g_tip_outline_generation = 0;
static CGPathRef g_tip_outline_path = NULL;
static float g_tip_outline_radius = 0.0f;
// Cursor style, from Rust's CursorStyle discriminant (see native_overlay.h).
#define CURSOR_STYLE_TIP_OUTLINE 0
#define CURSOR_STYLE_CIRCLE 1
#define CURSOR_STYLE_CROSSHAIR_DOT 2
// Cursor reach that is always invalidated, so the crosshair arms are not left behind on small brushes.
#define CURSOR_MIN_REACH_PX 8.0f
// Points the paper's drop shadow reaches past the artboard (14pt blur, 4pt downward offset). Repaints add this margin.
#define PAPER_SHADOW_MARGIN_PX 24.0f


@interface NativeBackgroundWorkspaceView : NSView
- (void)handleMouseDown:(NSEvent *)event;
- (void)handleMouseDragged:(NSEvent *)event;
- (void)handleMouseUp:(NSEvent *)event;
- (void)endStrokeWithLostUp;
- (void)invalidateCursorFromX:(float)oldX y:(float)oldY toX:(float)newX y:(float)newY;
- (NSRect)cursorRectAtX:(float)x y:(float)y;
- (void)invalidateDisplayInRect:(NSRect)rect;
- (void)setNeedsRedrawAroundArtboardFrom:(NSRect)oldArtboardRect;
- (void)setNeedsFullRedraw;
- (void)drawTailInDirtyRect:(NSRect)dirtyRect context:(CGContextRef)ctx;
- (void)drawCursorInDirtyRect:(NSRect)dirtyRect context:(CGContextRef)ctx;
@end

static NativeBackgroundWorkspaceView *g_active_workspace_view = nil;
// Stage 0 GPU canvas spike (SKETCH_GPU=1). Both stay nil when the spike is off, and every call below then behaves as before.
// With the GPU canvas on, the Metal view covers the window content and draws the whole frame: backdrop, paper shadow,
// paper, canvas and cursor. The CoreGraphics workspace is hidden then, so it draws nothing and gets no invalidations.
static NSView *g_gpu_canvas_view = nil;
static BOOL g_gpu_present_pending = NO;
// GPU stroke frame loop (SKETCH_GPU=1): a timer keeps frames coming while a stroke paints or a readback is in flight.
static BOOL g_gpu_tick_pending = NO;
static void sync_gpu_canvas_frame(void);
static GpuFrameState gpu_frame_state(NSView *contentView, CGFloat scale);
static void fill_gpu_cursor(GpuFrameState *state, NSView *contentView);
static void gpu_request_present(void);
static void gpu_canvas_upload_and_schedule(int32_t x, int32_t y, int32_t w, int32_t h);
static void gpu_canvas_fallback(const char *reason);

// Frame timing (SKETCH_TIMING=1): wall-clock seconds on the same base as NSEvent timestamps (time since boot).
static double g_last_input_time = 0.0;
static double timing_now(void) { return [[NSProcessInfo processInfo] systemUptime]; }

static BOOL is_point_in_ui(NSPoint loc, float winH) {
    // 1. Built-in Fixed UI Regions:
    // Top Navigation Bar: top 48px
    if (loc.y >= (winH - 48.0f)) {
        return YES;
    }
    // Left Sidebar Rail: left 56px (below the top nav bar)
    if (loc.x <= 56.0f && loc.y < (winH - 48.0f)) {
        return YES;
    }
    // Floating Zoom Controls Pill: [x: 56..200, y: (winH - 100)..(winH - 48)]
    // Built-in guard ensures zoom pill is 100% immune to being captured by the artboard
    if (loc.x >= 56.0f && loc.x <= 200.0f && loc.y >= (winH - 100.0f) && loc.y <= (winH - 48.0f)) {
        return YES;
    }

    // 2. Dynamic UI Rectangles registered by React (popovers, modals, zoom pill):
    return ui_web_rects_contain_point(&g_ui_blocking_rects[0][0], g_ui_blocking_count, (float)loc.x, (float)loc.y, winH);
}

static void release_owned_canvas_pixels(void *info, const void *data, size_t size) {
    (void)info;
    (void)size;
    free((void *)data);
}

static int32_t clamp_canvas_index(int32_t value, int32_t low, int32_t high) {
    return value < low ? low : (value > high ? high : value);
}

// Rebuilds the cached outline path when Rust reports a new generation. Otherwise it returns at once.
static void sync_tip_outline_path(void) {
    float radius = 0.0f;
    uint32_t generation = rust_overlay_sync_tip_outline(&radius);
    if (generation == g_tip_outline_generation) return;

    g_tip_outline_generation = generation;
    g_tip_outline_radius = radius;
    if (g_tip_outline_path) {
        CGPathRelease(g_tip_outline_path);
        g_tip_outline_path = NULL;
    }
    uint32_t count = rust_overlay_copy_tip_outline(NULL, 0);
    if (count < 3) return; // No outline (tiny, huge or missing tip): the cursor stays a circle.

    float *points = malloc((size_t)count * 2 * sizeof(float));
    if (!points) return;
    count = rust_overlay_copy_tip_outline(points, count);
    if (count >= 3) {
        CGMutablePathRef path = CGPathCreateMutable();
        CGPathMoveToPoint(path, NULL, points[0], points[1]);
        for (uint32_t i = 1; i < count; i++) {
            CGPathAddLineToPoint(path, NULL, points[i * 2], points[i * 2 + 1]);
        }
        CGPathCloseSubpath(path);
        g_tip_outline_path = path;
    }
    free(points);
}

// Crosshair with a centre dot: arms around a small gap, dark then light, like the outline.
static void draw_crosshair_cursor(CGContextRef ctx, float x, float y) {
    const float arm = 7.0f;
    const float gap = 2.0f;
    CGContextSaveGState(ctx);
    for (int pass = 0; pass < 2; pass++) {
        if (pass == 0) {
            CGContextSetRGBStrokeColor(ctx, 0.2, 0.2, 0.2, 0.4);
            CGContextSetLineWidth(ctx, 2.0);
        } else {
            CGContextSetRGBStrokeColor(ctx, 1.0, 1.0, 1.0, 0.9);
            CGContextSetLineWidth(ctx, 1.0);
        }
        CGContextBeginPath(ctx);
        CGContextMoveToPoint(ctx, x - arm, y);
        CGContextAddLineToPoint(ctx, x - gap, y);
        CGContextMoveToPoint(ctx, x + gap, y);
        CGContextAddLineToPoint(ctx, x + arm, y);
        CGContextMoveToPoint(ctx, x, y - arm);
        CGContextAddLineToPoint(ctx, x, y - gap);
        CGContextMoveToPoint(ctx, x, y + gap);
        CGContextAddLineToPoint(ctx, x, y + arm);
        CGContextStrokePath(ctx);
    }
    CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 0.9);
    CGContextFillEllipseInRect(ctx, CGRectMake(x - 1.0, y - 1.0, 2.0, 2.0));
    CGContextRestoreGState(ctx);
}

// Strokes the cached outline at the cursor: moved to the nib, turned by the live dab angle, scaled to the zoom and
// pressure size. Stroked dark then light, like the circle. Line widths are divided by the scale to stay 2 pt and 1 pt.
static void draw_tip_outline(CGContextRef ctx, float x, float y, float scale) {
    CGContextSaveGState(ctx);
    CGContextTranslateCTM(ctx, x, y);
    CGContextRotateCTM(ctx, rust_overlay_get_dab_angle());
    CGContextScaleCTM(ctx, scale, scale);

    CGContextSetRGBStrokeColor(ctx, 0.2, 0.2, 0.2, 0.4);
    CGContextSetLineWidth(ctx, 2.0 / scale);
    CGContextAddPath(ctx, g_tip_outline_path);
    CGContextStrokePath(ctx);

    CGContextSetRGBStrokeColor(ctx, 1.0, 1.0, 1.0, 0.9);
    CGContextSetLineWidth(ctx, 1.0 / scale);
    CGContextAddPath(ctx, g_tip_outline_path);
    CGContextStrokePath(ctx);
    CGContextRestoreGState(ctx);
}

@implementation NativeBackgroundWorkspaceView

// Draws only the canvas pixels under `dirtyRect` (window coords). Copies that canvas rect out of Rust while the
// session lock is held, so the CGImage owns its bytes and never points into Rust memory that might be replaced.
- (void)drawCanvasPixelsInDirtyRect:(NSRect)dirtyRect paperPath:(NSBezierPath *)paperPath context:(CGContextRef)ctx {
    NSRect visible = NSIntersectionRect(dirtyRect, g_artboard_rect);
    if (visible.size.width <= 0 || visible.size.height <= 0) return;

    int32_t bufW = 0;
    int32_t bufH = 0;
    rust_overlay_get_pixels(&bufW, &bufH);
    if (bufW <= 0 || bufH <= 0) return;

    // Window rect -> canvas pixel rect. Padded by one pixel so neighbouring invalidations overlap without seams.
    NSPoint c0 = [self canvasPointFromWindowPoint:NSMakePoint(NSMinX(visible), NSMinY(visible))];
    NSPoint c1 = [self canvasPointFromWindowPoint:NSMakePoint(NSMaxX(visible), NSMaxY(visible))];
    int32_t x0 = clamp_canvas_index((int32_t)floorf(fminf(c0.x, c1.x)) - 1, 0, bufW);
    int32_t y0 = clamp_canvas_index((int32_t)floorf(fminf(c0.y, c1.y)) - 1, 0, bufH);
    int32_t x1 = clamp_canvas_index((int32_t)ceilf(fmaxf(c0.x, c1.x)) + 1, 0, bufW);
    int32_t y1 = clamp_canvas_index((int32_t)ceilf(fmaxf(c0.y, c1.y)) + 1, 0, bufH);
    if (x1 <= x0 || y1 <= y0) return;

    int32_t w = x1 - x0;
    int32_t h = y1 - y0;
    size_t byteCount = (size_t)w * (size_t)h * 4;
    uint8_t *pixels = malloc(byteCount);
    if (!pixels) return;
    if (!rust_overlay_copy_display_rect(x0, y0, w, h, pixels, byteCount)) {
        free(pixels);
        return;
    }

    CGColorSpaceRef colorSpace = CGColorSpaceCreateDeviceRGB();
    CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, pixels, byteCount, release_owned_canvas_pixels);
    CGImageRef image = CGImageCreate(w, h, 8, 32, (size_t)w * 4, colorSpace,
                                     kCGImageAlphaLast | kCGBitmapByteOrder32Big, provider, NULL, NO,
                                     kCGRenderingIntentDefault);
    CGDataProviderRelease(provider);
    CGColorSpaceRelease(colorSpace);
    if (!image) return;

    // Canvas rect -> window rect. Canvas row 0 is the artboard top, so the image's first row lands on the top edge.
    NSPoint w0 = [self windowPointFromCanvasPoint:NSMakePoint(x0, y0)];
    NSPoint w1 = [self windowPointFromCanvasPoint:NSMakePoint(x1, y1)];
    NSRect destRect = NSMakeRect(fminf(w0.x, w1.x), fminf(w0.y, w1.y), fabs((double)(w1.x - w0.x)), fabs((double)(w1.y - w0.y)));

    CGContextSaveGState(ctx);
    [paperPath addClip]; // Clip strokes to artboard paper boundary
    // Zoomed-out pages average many canvas pixels into each screen pixel; high interpolation keeps that smooth.
    CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);
    CGContextDrawImage(ctx, destRect, image);
    CGContextRestoreGState(ctx);
    CGImageRelease(image);
}

- (BOOL)isFlipped {
    return NO;
}

- (BOOL)acceptsFirstResponder {
    return YES;
}

- (NSView *)hitTest:(NSPoint)point {
    // Return nil so AppKit naturally routes mouse clicks to WKWebView on top.
    // The NSEvent local monitor intercepts drawing strokes before hit-testing.
    return nil;
}

- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        [self setWantsLayer:YES];
        // Native rounded corners (12px / 0.75rem matching Tailwind rounded-xl)
        self.layer.cornerRadius = 12.0f;
        self.layer.masksToBounds = YES;
        self.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;

        NSTrackingAreaOptions options = (NSTrackingActiveAlways | NSTrackingMouseMoved | NSTrackingInVisibleRect);
        NSTrackingArea *trackingArea = [[NSTrackingArea alloc] initWithRect:self.bounds options:options owner:self userInfo:nil];
        [self addTrackingArea:trackingArea];
    }
    return self;
}

- (NSPoint)canvasPointFromWindowPoint:(NSPoint)windowLocation {
    int32_t bufW = 0;
    int32_t bufH = 0;
    rust_overlay_get_canvas_size(&bufW, &bufH);

    float scaleX = (g_artboard_rect.size.width > 0 && bufW > 0) ? ((float)bufW / g_artboard_rect.size.width) : 1.0f;
    float scaleY = (g_artboard_rect.size.height > 0 && bufH > 0) ? ((float)bufH / g_artboard_rect.size.height) : 1.0f;

    // Convert from window coordinates to artboard coordinates:
    float localX = windowLocation.x - g_artboard_rect.origin.x;
    float localY = windowLocation.y - g_artboard_rect.origin.y;

    // Cocoa Y=0 is at bottom; Rust canvas Y=0 is at top. Invert Y inside the artboard:
    float invY = g_artboard_rect.size.height - localY;

    float x = localX * scaleX;
    float y = invY * scaleY;

    return NSMakePoint(x, y);
}

- (NSPoint)windowPointFromCanvasPoint:(NSPoint)canvasPoint {
    int32_t bufW = 0;
    int32_t bufH = 0;
    rust_overlay_get_canvas_size(&bufW, &bufH);

    float scaleX = (g_artboard_rect.size.width > 0 && bufW > 0) ? ((float)bufW / g_artboard_rect.size.width) : 1.0f;
    float scaleY = (g_artboard_rect.size.height > 0 && bufH > 0) ? ((float)bufH / g_artboard_rect.size.height) : 1.0f;

    float localX = canvasPoint.x / scaleX;
    float invY = canvasPoint.y / scaleY;
    float localY = g_artboard_rect.size.height - invY;

    float winX = g_artboard_rect.origin.x + localX;
    float winY = g_artboard_rect.origin.y + localY;

    return NSMakePoint(winX, winY);
}

- (NSRect)windowRectFromCanvasRectX:(int32_t)cx y:(int32_t)cy w:(int32_t)cw h:(int32_t)ch {
    NSPoint p0 = [self windowPointFromCanvasPoint:NSMakePoint(cx, cy)];
    NSPoint p1 = [self windowPointFromCanvasPoint:NSMakePoint(cx + cw, cy + ch)];
    float minX = fminf(p0.x, p1.x);
    float maxX = fmaxf(p0.x, p1.x);
    float minY = fminf(p0.y, p1.y);
    float maxY = fmaxf(p0.y, p1.y);
    float pad = fmaxf(rust_overlay_get_diameter() * 2.5f, 48.0f);
    return NSMakeRect(minX - pad, minY - pad, (maxX - minX) + pad * 2.0f, (maxY - minY) + pad * 2.0f);
}

- (NSRect)artboardRectForCanvasRectX:(int32_t)cx y:(int32_t)cy w:(int32_t)cw h:(int32_t)ch bufferWidth:(int32_t)bufW bufferHeight:(int32_t)bufH {
    // The view is not flipped, and canvas row 0 is the artboard top edge.
    float scaleX = g_artboard_rect.size.width / (float)bufW;
    float scaleY = g_artboard_rect.size.height / (float)bufH;
    return NSMakeRect(g_artboard_rect.origin.x + cx * scaleX,
                      g_artboard_rect.origin.y + g_artboard_rect.size.height - (cy + ch) * scaleY,
                      cw * scaleX,
                      ch * scaleY);
}

// Invalidates the dab rect and the rect the previous tail was drawn at, as two separate rects.
// The new tail is not computed here: each computation copies the whole active layer, so it is computed once per
// redraw in drawTailPreviewInPaperPath, which then invalidates the new rect itself.
- (void)invalidateTailPreviewWithDirtyRect:(NSRect)dirtyRect {
    g_tail_redraw_pending = NO;
    [self invalidateDisplayInRect:dirtyRect];
    if (!NSIsEmptyRect(g_tail_preview_rect)) [self invalidateDisplayInRect:g_tail_preview_rect];
    g_tail_preview_rect = NSZeroRect;
}

// Window-space square that holds the brush cursor at `point`. It is sized for the largest the cursor can draw:
// the full-size circle or the cached outline's farthest point, whichever is bigger, plus the stroke width.
- (NSRect)cursorRectAtX:(float)x y:(float)y {
    float scaleX = [self canvasToWindowScaleX];
    float circleRadius = rust_overlay_get_diameter() * 0.5f * scaleX;
    float outlineRadius = g_tip_outline_radius * scaleX;
    float r = fmaxf(fmaxf(circleRadius, outlineRadius), CURSOR_MIN_REACH_PX) + 4.0f;
    return NSMakeRect(x - r, y - r, r * 2.0f, r * 2.0f);
}

- (float)canvasToWindowScaleX {
    int32_t bufW = 0;
    int32_t bufH = 0;
    rust_overlay_get_canvas_size(&bufW, &bufH);
    return (bufW > 0 && g_artboard_rect.size.width > 0) ? (g_artboard_rect.size.width / (float)bufW) : 1.0f;
}

// Invalidates the cursor where it was and where it is now, so no stale outline stays on screen. An old point with
// negative coordinates means no cursor was drawn there, so only the new rect is invalidated.
- (void)invalidateCursorFromX:(float)oldX y:(float)oldY toX:(float)newX y:(float)newY {
    NSRect newRect = [self cursorRectAtX:newX y:newY];
    if (oldX < 0 && oldY < 0) {
        [self invalidateDisplayInRect:newRect];
        return;
    }
    [self invalidateDisplayInRect:NSUnionRect([self cursorRectAtX:oldX y:oldY], newRect)];
}

// Closes a stroke whose mouse-up never arrived (focus change, up delivered to another window). The stroke keeps
// what it painted so far, the same as a normal pen-up with no tail.
- (void)endStrokeWithLostUp {
    if (!g_is_drawing) return;
    g_is_drawing = NO;
    int32_t ex = 0, ey = 0, ew = 0, eh = 0;
    if (rust_overlay_end_stroke_dirty(&ex, &ey, &ew, &eh) && ew > 0 && eh > 0) {
        gpu_canvas_upload_and_schedule(ex, ey, ew, eh);
    }
    g_tail_preview_rect = NSZeroRect;
    g_tail_redraw_pending = NO;
    g_last_pressure = 0.0f;
    [self setNeedsFullRedraw];
}

- (void)handleMouseDown:(NSEvent *)event {
    double handlerT0 = timing_now();
    g_last_input_time = [event timestamp];
    NSPoint loc = [event locationInWindow];
    float oldCursorX = g_cursor_x;
    float oldCursorY = g_cursor_y;
    g_cursor_x = (float)loc.x;
    g_cursor_y = (float)loc.y;
    [self invalidateCursorFromX:oldCursorX y:oldCursorY toX:g_cursor_x y:g_cursor_y];

    NSPoint cp = [self canvasPointFromWindowPoint:loc];
    BOOL isTablet = ([event type] == NSEventTypeTabletPoint) || ([event subtype] == NSEventSubtypeTabletPoint);

    float pressure = (float)[event pressure];
    // Krita: input without a tablet is full pressure, whatever the trackpad reports (force click).
    if (!isTablet) {
        pressure = 1.0f;
    }
    rust_record_pen_event(0, (float)loc.x, (float)loc.y, (float)cp.x, (float)cp.y, pressure, (float)[event tilt].x, (float)[event tilt].y, [event timestamp], (float)[self.window backingScaleFactor]);

    g_last_pressure = pressure;
    g_is_drawing = YES;

    NSPoint tilt = [event tilt];
    float tiltX = (float)tilt.x;
    float tiltY = (float)tilt.y;
    g_last_tilt_x = tiltX;
    g_last_tilt_y = tiltY;

    int32_t dx = 0, dy = 0, dw = 0, dh = 0;
    bool hasDirty = rust_overlay_begin_stroke_tilt_dirty((float)cp.x, (float)cp.y, pressure, [event timestamp], tiltX, tiltY, &dx, &dy, &dw, &dh);
    if (hasDirty && dw > 0 && dh > 0) {
        gpu_canvas_upload_and_schedule(dx, dy, dw, dh);
        [self invalidateTailPreviewWithDirtyRect:[self windowRectFromCanvasRectX:dx y:dy w:dw h:dh]];
    } else {
        [self setNeedsFullRedraw];
    }
    rust_timing_record(2, (timing_now() - handlerT0) * 1000.0);
}

- (void)handleMouseDragged:(NSEvent *)event {
    double handlerT0 = timing_now();
    g_last_input_time = [event timestamp];
    NSPoint loc = [event locationInWindow];
    float oldCursorX = g_cursor_x;
    float oldCursorY = g_cursor_y;
    g_cursor_x = (float)loc.x;
    g_cursor_y = (float)loc.y;
    [self invalidateCursorFromX:oldCursorX y:oldCursorY toX:g_cursor_x y:g_cursor_y];

    NSPoint cp = [self canvasPointFromWindowPoint:loc];
    BOOL isTablet = ([event type] == NSEventTypeTabletPoint) || ([event subtype] == NSEventSubtypeTabletPoint);

    float pressure = (float)[event pressure];
    // Krita: input without a tablet is full pressure, whatever the trackpad reports (force click).
    if (!isTablet) {
        pressure = 1.0f;
    }
    rust_record_pen_event(1, (float)loc.x, (float)loc.y, (float)cp.x, (float)cp.y, pressure, (float)[event tilt].x, (float)[event tilt].y, [event timestamp], (float)[self.window backingScaleFactor]);

    g_last_pressure = pressure;

    NSPoint tilt = [event tilt];
    float tiltX = (float)tilt.x;
    float tiltY = (float)tilt.y;
    g_last_tilt_x = tiltX;
    g_last_tilt_y = tiltY;

    int32_t dx = 0, dy = 0, dw = 0, dh = 0;
    bool hasDirty = rust_overlay_paint_event_tilt_dirty((float)cp.x, (float)cp.y, pressure, [event timestamp], tiltX, tiltY, &dx, &dy, &dw, &dh);
    if (hasDirty && dw > 0 && dh > 0) {
        gpu_canvas_upload_and_schedule(dx, dy, dw, dh);
        [self invalidateTailPreviewWithDirtyRect:[self windowRectFromCanvasRectX:dx y:dy w:dw h:dh]];
    } else {
        [self setNeedsFullRedraw];
    }
    rust_timing_record(2, (timing_now() - handlerT0) * 1000.0);
}

- (void)handleMouseUp:(NSEvent *)event {
    double handlerT0 = timing_now();
    g_last_input_time = [event timestamp];
    NSPoint loc = [event locationInWindow];
    NSPoint upPoint = [self canvasPointFromWindowPoint:loc];
    rust_record_pen_event(2, (float)loc.x, (float)loc.y, (float)upPoint.x, (float)upPoint.y, (float)[event pressure], (float)[event tilt].x, (float)[event tilt].y, [event timestamp], (float)[self.window backingScaleFactor]);
    float oldCursorX = g_cursor_x;
    float oldCursorY = g_cursor_y;
    g_cursor_x = (float)loc.x;
    g_cursor_y = (float)loc.y;
    [self invalidateCursorFromX:oldCursorX y:oldCursorY toX:g_cursor_x y:g_cursor_y];

    if (g_is_drawing) {
        g_is_drawing = NO;
        int32_t ex = 0, ey = 0, ew = 0, eh = 0;
        if (rust_overlay_end_stroke_dirty(&ex, &ey, &ew, &eh) && ew > 0 && eh > 0) {
            gpu_canvas_upload_and_schedule(ex, ey, ew, eh);
        }
        // Pen up: the tail is committed or dropped, so no preview rect survives and the reticle returns to nominal size.
        g_tail_preview_rect = NSZeroRect;
        g_tail_redraw_pending = NO;
        g_last_pressure = 0.0f;
        [self setNeedsFullRedraw];
    }
    rust_timing_record(2, (timing_now() - handlerT0) * 1000.0);
}

- (void)mouseMoved:(NSEvent *)event {
    NSPoint loc = [event locationInWindow];
    if (NSPointInRect(loc, g_artboard_rect)) {
        float oldX = g_cursor_x;
        float oldY = g_cursor_y;
        g_cursor_x = (float)loc.x;
        g_cursor_y = (float)loc.y;

        [self invalidateCursorFromX:oldX y:oldY toX:g_cursor_x y:g_cursor_y];
    } else {
        if (g_cursor_x >= 0 || g_cursor_y >= 0) {
            [self invalidateDisplayInRect:[self cursorRectAtX:g_cursor_x y:g_cursor_y]];
            g_cursor_x = -100.0f;
            g_cursor_y = -100.0f;
        }
    }
}

// Draws the release tail. The tail is never inside the dab dirty rect, so when it lies outside this pass's clip
// the new rect is invalidated and the next pass draws it from the cached preview.
- (void)drawTailPreviewInPaperPath:(NSBezierPath *)paperPath dirtyRect:(NSRect)dirtyRect context:(CGContextRef)ctx {
    int32_t rectX = 0;
    int32_t rectY = 0;
    int32_t rectW = 0;
    int32_t rectH = 0;
    const uint8_t *tailPixels = g_tail_redraw_pending
        ? rust_overlay_get_last_tail_preview(&rectX, &rectY, &rectW, &rectH)
        : rust_overlay_get_tail_preview(&rectX, &rectY, &rectW, &rectH);
    g_tail_redraw_pending = NO;
    int32_t bufW = 0;
    int32_t bufH = 0;
    rust_overlay_get_pixels(&bufW, &bufH);
    if (!tailPixels || rectW <= 0 || rectH <= 0 || bufW <= 0 || bufH <= 0) {
        g_tail_preview_rect = NSZeroRect;
        return;
    }

    NSRect tailRect = [self artboardRectForCanvasRectX:rectX y:rectY w:rectW h:rectH bufferWidth:bufW bufferHeight:bufH];
    g_tail_preview_rect = tailRect;
    if (!NSContainsRect(dirtyRect, tailRect)) {
        g_tail_redraw_pending = YES;
        [self invalidateDisplayInRect:tailRect];
    }

    CGColorSpaceRef colorSpace = CGColorSpaceCreateDeviceRGB();
    CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, tailPixels, (size_t)rectW * rectH * 4, NULL);
    CGImageRef tailImage = CGImageCreate(rectW, rectH, 8, 32, rectW * 4, colorSpace,
                                         kCGImageAlphaLast | kCGBitmapByteOrder32Big,
                                         provider, NULL, NO, kCGRenderingIntentDefault);
    CGDataProviderRelease(provider);
    CGColorSpaceRelease(colorSpace);
    if (tailImage) {
        CGContextSaveGState(ctx);
        [paperPath addClip]; // Keep the preview inside the artboard, like the canvas image
        CGContextDrawImage(ctx, tailRect, tailImage);
        CGContextRestoreGState(ctx);
        CGImageRelease(tailImage);
    }
}

// Invalidates a canvas rect. With the GPU canvas on, the Metal surface draws the whole frame each time, so this is one
// present request and the workspace is not touched. With it off, this is the workspace's own setNeedsDisplayInRect.
- (void)invalidateDisplayInRect:(NSRect)rect {
    if (g_gpu_canvas_view) {
        gpu_request_present();
        return;
    }
    [self setNeedsDisplayInRect:rect];
}

// Repaints only where the artboard was and where it is now, plus the shadow margin. A pan or zoom frame then
// repaints the paper area instead of the whole window.
- (void)setNeedsRedrawAroundArtboardFrom:(NSRect)oldArtboardRect {
    NSRect changedArea = NSUnionRect(oldArtboardRect, g_artboard_rect);
    if (NSIsEmptyRect(changedArea)) return;
    NSRect dirtyRect = NSInsetRect(changedArea, -PAPER_SHADOW_MARGIN_PX, -PAPER_SHADOW_MARGIN_PX);
    [self invalidateDisplayInRect:dirtyRect];
}

// Full repaint: one present with the GPU canvas on, else a display of the workspace.
- (void)setNeedsFullRedraw {
    if (g_gpu_canvas_view) {
        gpu_request_present();
        return;
    }
    [self setNeedsDisplay:YES];
}

- (void)drawRect:(NSRect)dirtyRect {
    double drawT0 = timing_now();
    CGContextRef ctx = [[NSGraphicsContext currentContext] CGContext];
    if (!ctx) return;

    // 1. Draw Native Workspace Backdrop with theme awareness (clipped to dirty rect)
    if (g_is_dark_theme) {
        // Dark theme workbench (#18181b / zinc-900)
        [[NSColor colorWithCalibratedRed:24.0f/255.0f green:24.0f/255.0f blue:27.0f/255.0f alpha:1.0f] setFill];
    } else {
        // Light theme workbench (#e4e4e7 / zinc-200 for clean contrast against white paper)
        [[NSColor colorWithCalibratedRed:228.0f/255.0f green:228.0f/255.0f blue:231.0f/255.0f alpha:1.0f] setFill];
    }
    NSRectFill(dirtyRect);

    if (g_artboard_rect.size.width <= 0 || g_artboard_rect.size.height <= 0) {
        return;
    }

    NSBezierPath *paperPath = [NSBezierPath bezierPathWithRoundedRect:g_artboard_rect xRadius:2.0f yRadius:2.0f];
    int32_t bufferWidth = 0;
    int32_t bufferHeight = 0;
    rust_overlay_get_pixels(&bufferWidth, &bufferHeight);

    // Only draw artboard and canvas if dirtyRect intersects the artboard
    if (NSIntersectsRect(dirtyRect, g_artboard_rect)) {
        // 2. Draw Artboard Paper Drop Shadow & Surface
        CGContextSaveGState(ctx);
        CGColorRef shadowColor = g_is_dark_theme
            ? CGColorCreateGenericRGB(0.0, 0.0, 0.0, 0.40)
            : CGColorCreateGenericRGB(0.0, 0.0, 0.0, 0.18);
        CGContextSetShadowWithColor(ctx, CGSizeMake(0, -4), 14.0f, shadowColor);
        CGColorRelease(shadowColor);

        // Clean white paper background
        [[NSColor whiteColor] setFill];
        [paperPath fill];
        CGContextRestoreGState(ctx); // Clear shadow state

        // Artboard subtle border
        if (g_is_dark_theme) {
            [[NSColor colorWithCalibratedWhite:0.3f alpha:0.4f] setStroke];
        } else {
            [[NSColor colorWithCalibratedWhite:0.75f alpha:0.8f] setStroke];
        }
        [paperPath setLineWidth:1.0f];
        [paperPath stroke];

        // 3. Draw the invalidated part of the Rust canvas onto the artboard paper. With the GPU canvas on, the Metal view draws it.
        if (!g_gpu_canvas_view) {
            [self drawCanvasPixelsInDirtyRect:dirtyRect paperPath:paperPath context:ctx];
        }
    }

    // 3.5. Release tail: canvas content. With the GPU canvas on, the overlay draws it above the Metal view instead.
    if (!g_gpu_canvas_view) {
        [self drawTailInDirtyRect:dirtyRect context:ctx];
    }
    // 4. Brush cursor. With the GPU canvas on, the present draws it, so the workspace does not.
    if (!g_gpu_canvas_view) {
        [self drawCursorInDirtyRect:dirtyRect context:ctx];
    }
    rust_timing_record(0, (timing_now() - drawT0) * 1000.0);
    // CPU path timing for the newest input this paint shows. Consumed once, so a repaint with no new input records nothing.
    // With the GPU canvas on, the render thread records these instead.
    //   frame_input_age (8): input age when drawRect starts.
    //   input_to_present (5): recorded when the CoreAnimation transaction that commits this paint completes. That is the
    //   same point the GPU path reaches (after the present is queued), not the end of drawRect, which is before commit.
    if (!g_gpu_canvas_view && g_last_input_time > 0.0) {
        double inputAt = g_last_input_time;
        g_last_input_time = 0.0;
        rust_timing_record(8, (drawT0 - inputAt) * 1000.0);
        [CATransaction setCompletionBlock:^{
            rust_timing_record(5, (timing_now() - inputAt) * 1000.0);
        }];
    }
}

// Draws the release tail over the canvas pixels. With the GPU canvas on the tail is already in the canvas texture (the
// stroke's display copy), so the workspace does not draw it.
- (void)drawTailInDirtyRect:(NSRect)dirtyRect context:(CGContextRef)ctx {
    if (g_artboard_rect.size.width <= 0 || g_artboard_rect.size.height <= 0) return;
    NSBezierPath *paperPath = [NSBezierPath bezierPathWithRoundedRect:g_artboard_rect xRadius:2.0f yRadius:2.0f];
    // Release-tail preview: Rust composites what releasing the pen now would commit, so the
    // tail to the cursor keeps the brush's tip shape, flow, texture and erase mode.
    if (g_is_drawing && g_cursor_x >= 0 && g_cursor_y >= 0) {
        [self drawTailPreviewInPaperPath:paperPath dirtyRect:dirtyRect context:ctx];
    }
}

// Draws the brush cursor on the CoreGraphics path. With the GPU canvas on, the present draws it instead.
- (void)drawCursorInDirtyRect:(NSRect)dirtyRect context:(CGContextRef)ctx {
    if (g_artboard_rect.size.width <= 0 || g_artboard_rect.size.height <= 0) return;
    int32_t bufferWidth = 0;
    int32_t bufferHeight = 0;
    rust_overlay_get_pixels(&bufferWidth, &bufferHeight);

    // Draw the live brush cursor under the pen nib: the tip outline when Rust has one, else the circle.
    // A cursor over a floating panel is hidden, not drawn under it.
    float winHeight = (float)self.window.contentView.bounds.size.height;
    if (g_cursor_x >= 0 && g_cursor_y >= 0 && NSPointInRect(NSMakePoint(g_cursor_x, g_cursor_y), g_artboard_rect)
        && !is_point_in_ui(NSMakePoint(g_cursor_x, g_cursor_y), winHeight)) {
        float diameter = rust_overlay_get_diameter();
        bool sizeDyn = rust_overlay_get_size_dynamics();
        float scaleX = (bufferWidth > 0 && g_artboard_rect.size.width > 0) ? (g_artboard_rect.size.width / (float)bufferWidth) : 1.0f;
        float pressureScale = (sizeDyn && g_last_pressure > 0.001f) ? fmaxf(0.08f, g_last_pressure) : 1.0f;
        float effectiveRadius = (diameter * 0.5f) * scaleX * pressureScale;
        effectiveRadius = fmaxf(effectiveRadius, 2.0f);

        int cursorStyle = rust_overlay_get_cursor_style();
        if (cursorStyle == CURSOR_STYLE_CROSSHAIR_DOT) {
            draw_crosshair_cursor(ctx, g_cursor_x, g_cursor_y);
            return;
        }
        if (cursorStyle == CURSOR_STYLE_TIP_OUTLINE) sync_tip_outline_path();
        if (cursorStyle == CURSOR_STYLE_TIP_OUTLINE && g_tip_outline_path) {
            draw_tip_outline(ctx, g_cursor_x, g_cursor_y, scaleX * pressureScale);
        } else {
            NSRect ringRect = NSMakeRect(g_cursor_x - effectiveRadius,
                                         g_cursor_y - effectiveRadius,
                                         effectiveRadius * 2.0f,
                                         effectiveRadius * 2.0f);
            NSBezierPath *ring = [NSBezierPath bezierPathWithOvalInRect:ringRect];
            [[NSColor colorWithCalibratedWhite:0.2f alpha:0.4f] setStroke];
            [ring setLineWidth:2.0f];
            [ring stroke];

            [[NSColor colorWithCalibratedWhite:1.0f alpha:0.9f] setStroke];
            [ring setLineWidth:1.0f];
            [ring stroke];
        }
    }
}

@end

// GPU canvas (SKETCH_GPU=1): a CAMetalLayer view over the whole window content, below the webview. It draws the whole frame
// (backdrop, paper shadow, paper, canvas and cursor), so the CoreGraphics workspace is hidden while it runs. It never takes
// clicks, so input keeps going to the canvas monitor and the webview. Its size follows the window. A resize or a backing
// scale change only requests a present: syncing inline would re-enter setFrame.
@interface NativeGpuCanvasView : NSView
@end

@implementation NativeGpuCanvasView

+ (Class)layerClass {
    return [CAMetalLayer class];
}

- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        self.wantsLayer = YES;
    }
    return self;
}

- (NSView *)hitTest:(NSPoint)point {
    return nil;
}

- (BOOL)isOpaque {
    return NO;
}

- (void)setFrameSize:(NSSize)newSize {
    [super setFrameSize:newSize];
    gpu_request_present();
}

- (void)viewDidChangeBackingProperties {
    [super viewDidChangeBackingProperties];
    gpu_request_present();
}

@end

// Presents one frame of the one-surface scene. The Metal view covers the window, so this gathers the state (view size,
// artboard, theme and cursor) and queues it for the render thread, which draws the newest one. It never waits for the GPU.
static void sync_gpu_canvas_frame(void) {
    if (!g_gpu_canvas_view || !g_active_workspace_view.superview) return;
    // One frame of GPU stroke work (flush, display copy, readback). A failure drops the GPU canvas; Rust already replayed
    // any stroke on CPU, so the CPU workspace paints the same pixels.
    if (!rust_gpu_stroke_frame()) {
        gpu_canvas_fallback("GPU stroke failed");
        return;
    }
    NSView *contentView = g_active_workspace_view.superview;
    CGFloat scale = contentView.window.backingScaleFactor;
    if (scale <= 0) scale = 1.0;
    g_gpu_canvas_view.layer.contentsScale = scale;
    if (!NSEqualRects(g_gpu_canvas_view.frame, contentView.bounds)) {
        [g_gpu_canvas_view setFrame:contentView.bounds];
    }
    // The call only queues the frame for the render thread, which never waits on the main thread. The newest input's age
    // goes with it, and the render thread records input_to_present once that frame is presented.
    GpuFrameState state = gpu_frame_state(contentView, scale);
    double presentT0 = timing_now();
    state.input_age_ms = g_last_input_time > 0.0 ? (presentT0 - g_last_input_time) * 1000.0 : -1.0;
    BOOL presented = rust_gpu_canvas_present(&state);
    rust_timing_record(3, (timing_now() - presentT0) * 1000.0);
    g_last_input_time = 0.0;
    if (!presented) {
        gpu_canvas_fallback("present failed");
        return;
    }
    if (rust_gpu_stroke_needs_frame() && !g_gpu_tick_pending) {
        g_gpu_tick_pending = YES;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(8 * NSEC_PER_MSEC)), dispatch_get_main_queue(), ^{
            g_gpu_tick_pending = NO;
            rust_timing_record(4, 0.0);
            sync_gpu_canvas_frame();
        });
    }
}

// Gathers the native state for one present. Main thread only. It reads the brush through the session lock and the canvas
// size, never the canvas pixels, so it cannot block on a GPU readback.
static GpuFrameState gpu_frame_state(NSView *contentView, CGFloat scale) {
    GpuFrameState state;
    memset(&state, 0, sizeof(state));
    state.view_width_pt = (float)contentView.bounds.size.width;
    state.view_height_pt = (float)contentView.bounds.size.height;
    state.px_per_pt = (float)scale;
    state.artboard_x_pt = (float)g_artboard_rect.origin.x;
    state.artboard_y_pt = (float)g_artboard_rect.origin.y;
    state.artboard_w_pt = (float)g_artboard_rect.size.width;
    state.artboard_h_pt = (float)g_artboard_rect.size.height;
    state.dark = g_is_dark_theme ? 1 : 0;
    state.dab_angle = rust_overlay_get_dab_angle();
    state.cursor_style = rust_overlay_get_cursor_style();
    fill_gpu_cursor(&state, contentView);
    return state;
}

// The cursor for this present, with the rules of drawCursorInDirtyRect: shown over the artboard and not over a panel. The
// ring radius and the outline scale follow the canvas scale and the pressure.
static void fill_gpu_cursor(GpuFrameState *state, NSView *contentView) {
    NSPoint cursor = NSMakePoint(g_cursor_x, g_cursor_y);
    float winHeight = (float)contentView.bounds.size.height;
    BOOL visible = g_cursor_x >= 0 && g_cursor_y >= 0 && NSPointInRect(cursor, g_artboard_rect) && !is_point_in_ui(cursor, winHeight);
    state->cursor_visible = visible ? 1 : 0;
    if (!visible) return;
    int32_t bufferWidth = 0;
    int32_t bufferHeight = 0;
    rust_overlay_get_canvas_size(&bufferWidth, &bufferHeight);
    float scaleX = (bufferWidth > 0 && g_artboard_rect.size.width > 0) ? (g_artboard_rect.size.width / (float)bufferWidth) : 1.0f;
    float pressureScale = (rust_overlay_get_size_dynamics() && g_last_pressure > 0.001f) ? fmaxf(0.08f, g_last_pressure) : 1.0f;
    state->cursor_x_pt = g_cursor_x;
    state->cursor_y_pt = g_cursor_y;
    state->cursor_ring_radius_pt = fmaxf((rust_overlay_get_diameter() * 0.5f) * scaleX * pressureScale, 2.0f);
    state->cursor_pt_per_canvas_px = scaleX * pressureScale;
}

// Asks for one present at the end of the current event. Several requests in one turn share one present. With the GPU
// canvas off this does nothing.
static void gpu_request_present(void) {
    if (!g_gpu_canvas_view || g_gpu_present_pending) return;
    g_gpu_present_pending = YES;
    dispatch_async(dispatch_get_main_queue(), ^{
        g_gpu_present_pending = NO;
        sync_gpu_canvas_frame();
    });
}

// Uploads a CPU dirty rect (w or h <= 0 means the whole canvas) and schedules one present. Runs on the main thread. With the
// GPU canvas off, does nothing.
static void gpu_canvas_upload_and_schedule(int32_t x, int32_t y, int32_t w, int32_t h) {
    if (!g_gpu_canvas_view) return;
    if (!rust_overlay_gpu_upload(x, y, w, h)) {
        gpu_canvas_fallback("texture upload failed");
        return;
    }
    gpu_request_present();
}

// Drops the GPU canvas after a failure. The Metal view goes and the CoreGraphics workspace is shown again, so it paints the
// canvas, tail and cursor as it does with SKETCH_GPU off. The reason is logged to stderr.
static void gpu_canvas_fallback(const char *reason) {
    fprintf(stderr, "[GPU canvas] falling back to CPU paint: %s\n", reason);
    rust_gpu_stroke_abandon();
    rust_gpu_canvas_disable();
    [g_gpu_canvas_view removeFromSuperview];
    g_gpu_canvas_view = nil;
    g_gpu_present_pending = NO;
    g_active_workspace_view.hidden = NO;
    [g_active_workspace_view setNeedsFullRedraw];
}

// Adds the Metal view over the window content, below the webview and above the CoreGraphics workspace, then starts the
// presenter. The workspace is hidden while the GPU path runs. If the presenter cannot start, the Metal view is removed and
// the app keeps today's CPU path.
void attach_gpu_canvas_spike(void) {
    if (!g_active_workspace_view || g_gpu_canvas_view) return;
    NSView *contentView = g_active_workspace_view.superview;
    if (!contentView) return;

    NativeGpuCanvasView *metalView = [[NativeGpuCanvasView alloc] initWithFrame:contentView.bounds];
    metalView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    [contentView addSubview:metalView positioned:NSWindowAbove relativeTo:g_active_workspace_view];

    CGFloat scale = contentView.window.backingScaleFactor;
    if (scale <= 0) scale = 1.0;
    BOOL started = rust_gpu_canvas_start((__bridge void *)metalView,
                                         (float)contentView.bounds.size.width,
                                         (float)contentView.bounds.size.height,
                                         (float)scale);
    if (!started) {
        [metalView removeFromSuperview];
        return;
    }
    g_gpu_canvas_view = metalView;
    g_active_workspace_view.hidden = YES;
    gpu_canvas_upload_and_schedule(0, 0, 0, 0);
    sync_gpu_canvas_frame();
}

void set_native_overlay_modal_open(bool is_open) {
    g_modal_open = is_open;
}

void set_native_overlay_pan_active(bool is_panning) {
    g_pan_active = is_panning;
}

void trigger_native_overlay_repaint(void) {
    if (g_active_workspace_view) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [g_active_workspace_view setNeedsFullRedraw];
            // Display refreshes (clear, eraser, open, new) change pixels the CPU did not report as a dirty rect.
            gpu_canvas_upload_and_schedule(0, 0, 0, 0);
        });
    }
}

void update_canvas_artboard_rect(float x, float y, float width, float height) {
    if (!g_active_workspace_view) return;
    void (^applyBlock)(void) = ^{
        NSWindow *window = [g_active_workspace_view window];
        if (!window) return;
        float winH = (float)window.contentView.bounds.size.height;
        // Invert Y for Cocoa window coordinates (0 is bottom-left):
        NSRect newArtboardRect = NSMakeRect(x, winH - y - height, width, height);
        if (NSEqualRects(newArtboardRect, g_artboard_rect)) return;
        NSRect oldArtboardRect = g_artboard_rect;
        g_artboard_rect = newArtboardRect;
        sync_gpu_canvas_frame();
        [g_active_workspace_view setNeedsRedrawAroundArtboardFrom:oldArtboardRect];
    };

    if ([NSThread isMainThread]) {
        applyBlock();
    } else {
        dispatch_async(dispatch_get_main_queue(), applyBlock);
    }
}

void set_ui_blocking_rects(const float *rects, uint32_t count) {
    if (!g_active_workspace_view) return;
    uint32_t safeCount = (count < MAX_UI_BLOCKING_RECTS) ? count : MAX_UI_BLOCKING_RECTS;

    if (safeCount == 0 || !rects) {
        void (^clearBlock)(void) = ^{
            g_ui_blocking_count = 0;
        };
        if ([NSThread isMainThread]) {
            clearBlock();
        } else {
            dispatch_async(dispatch_get_main_queue(), clearBlock);
        }
        return;
    }

    // Retain rect data in NSData so we do not read from a dropped Rust buffer
    NSData *data = [NSData dataWithBytes:rects length:(safeCount * 4 * sizeof(float))];
    void (^applyBlock)(void) = ^{
        // Stored as web rects. is_point_in_ui converts them with the window height current at each event.
        memcpy(g_ui_blocking_rects, [data bytes], safeCount * 4 * sizeof(float));
        g_ui_blocking_count = safeCount;
    };

    if ([NSThread isMainThread]) {
        applyBlock();
    } else {
        dispatch_async(dispatch_get_main_queue(), applyBlock);
    }
}

void set_workspace_theme(bool is_dark) {
    g_is_dark_theme = is_dark;
    if (g_active_workspace_view) {
        void (^applyBlock)(void) = ^{
            [g_active_workspace_view setNeedsFullRedraw];
        };
        if ([NSThread isMainThread]) {
            applyBlock();
        } else {
            dispatch_async(dispatch_get_main_queue(), applyBlock);
        }
    }
}

void setup_native_canvas_overlay(void *ns_window_ptr, void *ns_view_ptr) {
    if (!ns_window_ptr || !ns_view_ptr) return;

    @autoreleasepool {
        @try {
            NSWindow *window = (__bridge NSWindow *)ns_window_ptr;
            NSView *webView = (__bridge NSView *)ns_view_ptr;
            NSView *contentView = [window contentView];
            if (!contentView) return;

            // Detect initial macOS system appearance so theme matches before React mounts
            @try {
                NSAppearance *appearance = [window effectiveAppearance] ?: [NSApp effectiveAppearance];
                NSAppearanceName matched = [appearance bestMatchFromAppearancesWithNames:@[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]];
                g_is_dark_theme = ![matched isEqualToString:NSAppearanceNameAqua];
            } @catch (id ex) {}

            // Ensure window supports smooth transparency & rounded corners
            [window setOpaque:NO];
            [window setBackgroundColor:[NSColor clearColor]];
            [contentView setWantsLayer:YES];
            contentView.layer.cornerRadius = 12.0f;
            contentView.layer.masksToBounds = YES;

            // Initialize Native Background View to fill the ENTIRE window
            NativeBackgroundWorkspaceView *workspaceView = [[NativeBackgroundWorkspaceView alloc] initWithFrame:contentView.bounds];

            // Safely place native workspace view BEHIND the transparent WKWebView
            [contentView addSubview:workspaceView positioned:NSWindowBelow relativeTo:nil];
            g_active_workspace_view = workspaceView;

            // Ensure WKWebView transparent background so native canvas & backdrop show through
            @try {
                if ([webView respondsToSelector:@selector(setValue:forKey:)]) {
                    [webView setValue:@NO forKey:@"drawsBackground"];
                }
                if ([webView respondsToSelector:@selector(setUnderPageBackgroundColor:)]) {
                    [(id)webView performSelector:@selector(setUnderPageBackgroundColor:) withObject:[NSColor clearColor]];
                }
            } @catch (id ex) {}

            // Diagnostic (SKETCH_HIDE_WEBVIEW=1): hides the WKWebView two seconds after startup, to see whether the web layer
            // adds delay. Drawing input is unaffected: the event monitor below sees each event in this window before AppKit
            // hit-tests it, and a stroke it consumes never reaches the webview.
            const char *hideWebView = getenv("SKETCH_HIDE_WEBVIEW");
            if (hideWebView && strcmp(hideWebView, "1") == 0) {
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(2 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
                    webView.hidden = YES;
                    NSLog(@"[NativeOverlay] SKETCH_HIDE_WEBVIEW: WKWebView hidden");
                });
            }

            // Immediate initial repaint to paint workspace theme backdrop right on launch
            [workspaceView setNeedsDisplay:YES];
            [contentView setNeedsDisplay:YES];
            dispatch_async(dispatch_get_main_queue(), ^{
                if (g_active_workspace_view) {
                    [g_active_workspace_view setNeedsDisplay:YES];
                }
            });

            rust_overlay_init(1000, 1000);

            // Disable AppKit mouse coalescing so the native drawing engine receives
            // every single raw high-frequency hardware sample (120Hz-240Hz stylus/tablet points)
            // without macOS dropping or compressing intermediate samples.
            [NSEvent setMouseCoalescingEnabled:NO];

            // First-class Apple AppKit Local Event Monitor
            [NSEvent addLocalMonitorForEventsMatchingMask:
                (NSEventMaskLeftMouseDown | NSEventMaskLeftMouseDragged | NSEventMaskLeftMouseUp | NSEventMaskMouseMoved | NSEventMaskTabletPoint)
                handler:^NSEvent *(NSEvent *event) {
                    @try {
                        if (!g_active_workspace_view) {
                            return event;
                        }

                        NSWindow *mainCanvasWin = [g_active_workspace_view window];
                        // If event occurred in another window (e.g. detached secondary panel window),
                        // never intercept as canvas drawing: always pass through to WebKit!
                        if (!mainCanvasWin || [event window] != mainCanvasWin) {
                            return event;
                        }

                        NSPoint loc = [event locationInWindow];
                        float winH = (float)mainCanvasWin.contentView.bounds.size.height;

                        // A new press while a stroke is still open means that stroke's mouse-up was lost. End it before
                        // routing this press, so a press on a panel cannot keep painting the old stroke.
                        if ([event type] == NSEventTypeLeftMouseDown && g_is_drawing) {
                            [g_active_workspace_view endStrokeWithLostUp];
                        }

                        // Hover tracking for brush reticle. Over a panel the reticle is hidden, not moved under it.
                        if ([event type] == NSEventTypeMouseMoved || (!g_is_drawing && [event type] == NSEventTypeTabletPoint)) {
                            if (NSPointInRect(loc, g_artboard_rect) && !is_point_in_ui(loc, winH)) {
                                float oldCursorX = g_cursor_x;
                                float oldCursorY = g_cursor_y;
                                g_cursor_x = (float)loc.x;
                                g_cursor_y = (float)loc.y;
                                [g_active_workspace_view invalidateCursorFromX:oldCursorX y:oldCursorY toX:g_cursor_x y:g_cursor_y];
                            } else if (g_cursor_x >= 0) {
                                [g_active_workspace_view invalidateDisplayInRect:[g_active_workspace_view cursorRectAtX:g_cursor_x y:g_cursor_y]];
                                g_cursor_x = -100.0f;
                                g_cursor_y = -100.0f;
                            }
                            return event; // Always pass hover to React UI
                        }

                        // Active Drawing: If already drawing a stroke, drag/tablet movement and up must continue/end the stroke
                        if (g_is_drawing) {
                            if ([event type] == NSEventTypeLeftMouseDragged || [event type] == NSEventTypeTabletPoint) {
                                [g_active_workspace_view handleMouseDragged:event];
                                return nil;
                            } else if ([event type] == NSEventTypeLeftMouseUp) {
                                [g_active_workspace_view handleMouseUp:event];
                                return nil;
                            }
                        }

                        // 1. If point is on React UI (top bar, sidebar rail, popover, modal, zoom pill):
                        // Pass event directly through to WKWebView!
                        if (is_point_in_ui(loc, winH)) {
                            return event;
                        }

                        // 2. If a modal is open or workspace pan is active:
                        // Pass event through to React!
                        if (g_modal_open || g_pan_active) {
                            return event;
                        }

                        // 3. If point is OUTSIDE the artboard paper:
                        // Pass event through to React for canvas panning and shortcuts!
                        if (!NSPointInRect(loc, g_artboard_rect)) {
                            return event;
                        }

                        // 4. Point is directly ON THE ARTBOARD (and no UI blocking):
                        // Draw via Native Rust Brush Engine with zero latency!
                        if ([event type] == NSEventTypeLeftMouseDown) {
                            [g_active_workspace_view handleMouseDown:event];
                            return nil;
                        }
                    } @catch (id ex) {
                        NSLog(@"[NativeOverlay] Monitor Exception: %@", ex);
                    }
                    return event;
                }
            ];

            NSLog(@"[NativeOverlay] Native Background Workspace View initialized successfully!");
        } @catch (NSException *exception) {
            NSLog(@"[NativeOverlay] Setup Exception: %@", exception);
        }
    }
}

void set_native_app_dock_icon(const uint8_t *bytes, uint32_t length) {
    // If running as a bundled macOS application (.app), do NOT override the dock icon!
    // macOS LaunchServices natively renders icon.icns, which enables macOS 15 Sequoia
    // system icon styles (Clear / Liquid Glass, Tinted, and Default).
    NSString *bundlePath = [[NSBundle mainBundle] bundlePath];
    if ([bundlePath hasSuffix:@".app"]) {
        return;
    }

    // Only apply programmatic icon when running as an unbundled binary (e.g. `tauri dev`)
    if (bytes != NULL && length > 0) {
        @try {
            NSData *data = [NSData dataWithBytes:bytes length:length];
            NSImage *image = [[NSImage alloc] initWithData:data];
            if (image != nil) {
                dispatch_async(dispatch_get_main_queue(), ^{
                    [NSApp setApplicationIconImage:image];
                });
            }
        } @catch (NSException *ex) {
            NSLog(@"[NativeOverlay] set_native_app_dock_icon Exception: %@", ex);
        }
    }
}
