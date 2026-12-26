#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#import "native_overlay.h"

#define MAX_UI_BLOCKING_RECTS 256

static BOOL g_modal_open = NO;
static BOOL g_pan_active = NO;
static float g_last_pressure = 0.0f;
static float g_last_tilt_x = 0.0f;
static float g_last_tilt_y = 0.0f;
static float g_cursor_x = -100.0f;
static float g_cursor_y = -100.0f;
static BOOL g_is_drawing = NO;

static NSRect g_artboard_rect = { { 0, 0 }, { 0, 0 } };
static NSRect g_ui_blocking_rects[MAX_UI_BLOCKING_RECTS];
static uint32_t g_ui_blocking_count = 0;
static BOOL g_is_dark_theme = YES;

// Layer tree on the workspace view (bottom to top): backdrop (drawRect), g_paper_layer (shadow, paper, border)
// holding g_canvas_layer (clip) with a grid of tile sublayers (canvas pixels), then g_overlay_view (cursor reticle and release tail).
// Pan and zoom only move frames; a pixel change re-presents only the tiles its dirty rect touches.
static CALayer *g_paper_layer = nil;
static CALayer *g_canvas_layer = nil;
static NSView *g_overlay_view = nil;
// Canvas pixels are a grid of tile sublayers inside g_canvas_layer. Each tile owns its own RGBA copy (see canvas_tile_present).
#define CANVAS_TILE_PX 256
// Each tile image carries this many neighbour pixels on every side, so filtering at a tile edge samples real pixels, not clamped ones.
#define CANVAS_TILE_GUTTER_PX 2
static NSMutableArray<CALayer *> *g_canvas_tiles = nil;   // row-major: index = row * g_canvas_tile_cols + col
static int32_t g_canvas_tile_cols = 0;
static int32_t g_canvas_tile_rows = 0;
static int32_t g_canvas_pixels_w = 0;   // page size in canvas pixels
static int32_t g_canvas_pixels_h = 0;


@interface NativeBackgroundWorkspaceView : NSView
- (void)handleMouseDown:(NSEvent *)event;
- (void)handleMouseDragged:(NSEvent *)event;
- (void)handleMouseUp:(NSEvent *)event;
- (void)drawOverlayContent:(NSRect)dirtyRect;
@end

static NativeBackgroundWorkspaceView *g_active_workspace_view = nil;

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
    for (uint32_t i = 0; i < g_ui_blocking_count; i++) {
        if (NSPointInRect(loc, g_ui_blocking_rects[i])) {
            return YES;
        }
    }
    return NO;
}

static int32_t clamp_canvas_index(int32_t value, int32_t low, int32_t high) {
    return value < low ? low : (value > high ? high : value);
}

// Theme-dependent paper look: white sheet, border and drop shadow (values match the former CoreGraphics drawing).
static void paper_layer_apply_style(void) {
    g_paper_layer.backgroundColor = [NSColor whiteColor].CGColor;
    g_paper_layer.borderWidth = 1.0f;
    NSColor *border = g_is_dark_theme
        ? [NSColor colorWithCalibratedWhite:0.3f alpha:0.4f]
        : [NSColor colorWithCalibratedWhite:0.75f alpha:0.8f];
    g_paper_layer.borderColor = border.CGColor;
    g_paper_layer.shadowColor = [NSColor blackColor].CGColor;
    g_paper_layer.shadowOpacity = g_is_dark_theme ? 0.40f : 0.18f;
    g_paper_layer.shadowOffset = CGSizeMake(0, -4);
    g_paper_layer.shadowRadius = 14.0f;
}

static void install_canvas_layers(NSView *host) {
    g_paper_layer = [CALayer layer];
    g_paper_layer.cornerRadius = 2.0f;
    g_canvas_layer = [CALayer layer];
    g_canvas_layer.masksToBounds = YES;   // clips the page to the paper's rounded corners
    g_canvas_layer.cornerRadius = 2.0f;
    // Zoomed-out pages average many canvas pixels per screen pixel: trilinear filtering keeps that smooth.
    g_canvas_layer.minificationFilter = kCAFilterTrilinear;
    g_canvas_layer.magnificationFilter = kCAFilterLinear;
    [g_paper_layer addSublayer:g_canvas_layer];
    [host.layer addSublayer:g_paper_layer];
    paper_layer_apply_style();
}

static void canvas_tiles_layout(void);

// Moves the paper to the artboard rect (window coords). Implicit animations are off so the frame jumps with the pan.
static void paper_layer_set_frame(NSRect artboardRect, CGFloat backingScale) {
    CGRect bounds = CGRectMake(0, 0, artboardRect.size.width, artboardRect.size.height);
    CGPathRef shadowPath = CGPathCreateWithRoundedRect(bounds, 2.0f, 2.0f, NULL);
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    g_paper_layer.frame = artboardRect;
    g_paper_layer.shadowPath = shadowPath;
    g_canvas_layer.frame = bounds;
    g_canvas_layer.contentsScale = backingScale;
    [CATransaction commit];
    CGPathRelease(shadowPath);
    canvas_tiles_layout();
}

// Frees a tile's owned RGBA bytes once Core Animation drops the CGImage that wraps them.
static void canvas_tile_free_bytes(void *info, const void *data, size_t size) {
    (void)info;
    (void)size;
    free((void *)data);
}

// Rounds a layer-space coordinate to the device pixel grid. Shared edges round to the same value,
// so neighbouring tiles abut exactly and no fractional edge leaves a notch showing the paper.
static CGFloat snap_to_device_px(CGFloat value, CGFloat scale) {
    if (scale <= 0) return value;
    return round(value * scale) / scale;
}

// Tile frame in g_canvas_layer coordinates. Edges come from the same pixel index and snap to device pixels.
// Canvas row 0 is the artboard top edge, so the layer's y axis is flipped against the pixel rows.
static CGRect canvas_tile_frame(int32_t col, int32_t row) {
    CGRect bounds = g_canvas_layer.bounds;
    CGFloat deviceScale = g_canvas_layer.contentsScale;
    CGFloat scaleX = bounds.size.width / (CGFloat)g_canvas_pixels_w;
    CGFloat scaleY = bounds.size.height / (CGFloat)g_canvas_pixels_h;
    int32_t x0 = col * CANVAS_TILE_PX;
    int32_t y0 = row * CANVAS_TILE_PX;
    int32_t x1 = MIN(x0 + CANVAS_TILE_PX, g_canvas_pixels_w);
    int32_t y1 = MIN(y0 + CANVAS_TILE_PX, g_canvas_pixels_h);
    CGFloat left = snap_to_device_px(x0 * scaleX, deviceScale);
    CGFloat right = snap_to_device_px(x1 * scaleX, deviceScale);
    CGFloat top = snap_to_device_px(bounds.size.height - y0 * scaleY, deviceScale);
    CGFloat bottom = snap_to_device_px(bounds.size.height - y1 * scaleY, deviceScale);
    return CGRectMake(left, bottom, right - left, top - bottom);
}

// Positions every tile for the current page and paper size. Runs on pan/zoom (frame only, no pixel upload).
static void canvas_tiles_layout(void) {
    if (!g_canvas_tiles) return;
    CGFloat contentsScale = g_canvas_layer.contentsScale;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    for (int32_t row = 0; row < g_canvas_tile_rows; row++) {
        for (int32_t col = 0; col < g_canvas_tile_cols; col++) {
            CALayer *tile = g_canvas_tiles[(NSUInteger)(row * g_canvas_tile_cols + col)];
            tile.frame = canvas_tile_frame(col, row);
            tile.contentsScale = contentsScale;
        }
    }
    [CATransaction commit];
}

// Removes every tile layer. Contents are dropped with the layers, so no CGImage outlives its bytes.
static void canvas_tiles_destroy(void) {
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    for (CALayer *tile in g_canvas_tiles) {
        tile.contents = nil;
        [tile removeFromSuperlayer];
    }
    [CATransaction commit];
    g_canvas_tiles = nil;
    g_canvas_tile_cols = 0;
    g_canvas_tile_rows = 0;
    g_canvas_pixels_w = 0;
    g_canvas_pixels_h = 0;
}

// Builds the tile grid for a page size. Tile layers stay empty until canvas_tile_present fills them.
static void canvas_tiles_build(int32_t pageW, int32_t pageH) {
    canvas_tiles_destroy();
    g_canvas_pixels_w = pageW;
    g_canvas_pixels_h = pageH;
    g_canvas_tile_cols = (pageW + CANVAS_TILE_PX - 1) / CANVAS_TILE_PX;
    g_canvas_tile_rows = (pageH + CANVAS_TILE_PX - 1) / CANVAS_TILE_PX;
    g_canvas_tiles = [NSMutableArray arrayWithCapacity:(NSUInteger)(g_canvas_tile_cols * g_canvas_tile_rows)];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    for (NSUInteger i = 0; i < (NSUInteger)(g_canvas_tile_cols * g_canvas_tile_rows); i++) {
        CALayer *tile = [CALayer layer];
        // Zoomed-out tiles average many canvas pixels per screen pixel: trilinear keeps the downscale smooth.
        tile.minificationFilter = kCAFilterTrilinear;
        tile.magnificationFilter = kCAFilterLinear;
        [g_canvas_layer addSublayer:tile];
        [g_canvas_tiles addObject:tile];
    }
    [CATransaction commit];
    canvas_tiles_layout();
}

// Copies one tile plus its gutter from Rust and presents it. contentsRect crops the gutter away,
// so the layer shows exactly its interior while filtering reads the neighbour pixels around it.
static void canvas_tile_present(int32_t col, int32_t row) {
    int32_t x0 = col * CANVAS_TILE_PX;
    int32_t y0 = row * CANVAS_TILE_PX;
    int32_t w = MIN(CANVAS_TILE_PX, g_canvas_pixels_w - x0);
    int32_t h = MIN(CANVAS_TILE_PX, g_canvas_pixels_h - y0);
    int32_t gutterLeft = MIN(CANVAS_TILE_GUTTER_PX, x0);
    int32_t gutterTop = MIN(CANVAS_TILE_GUTTER_PX, y0);
    int32_t gutterRight = MIN(CANVAS_TILE_GUTTER_PX, g_canvas_pixels_w - (x0 + w));
    int32_t gutterBottom = MIN(CANVAS_TILE_GUTTER_PX, g_canvas_pixels_h - (y0 + h));
    int32_t imageW = gutterLeft + w + gutterRight;
    int32_t imageH = gutterTop + h + gutterBottom;
    size_t byteCount = (size_t)imageW * (size_t)imageH * 4;
    uint8_t *pixels = malloc(byteCount);
    if (!pixels) return;
    // Rust copies the rect under its own lock, so the bytes are a consistent snapshot.
    if (!rust_overlay_copy_display_rect(x0 - gutterLeft, y0 - gutterTop, imageW, imageH, pixels, byteCount)) {
        free(pixels);
        return;
    }
    CGColorSpaceRef colorSpace = CGColorSpaceCreateDeviceRGB();
    // The provider owns `pixels` and frees them through canvas_tile_free_bytes when the image goes away.
    CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, pixels, byteCount, canvas_tile_free_bytes);
    CGImageRef image = CGImageCreate(imageW, imageH, 8, 32, (size_t)imageW * 4, colorSpace,
                                     kCGImageAlphaLast | kCGBitmapByteOrder32Big, provider, NULL, NO,
                                     kCGRenderingIntentDefault);
    CGDataProviderRelease(provider);
    CGColorSpaceRelease(colorSpace);
    if (!image) return;
    // Unit-space crop of the interior: the gutter pixels are sampled for filtering but never drawn.
    CGRect interiorRect = CGRectMake((CGFloat)gutterLeft / imageW, (CGFloat)gutterTop / imageH,
                                     (CGFloat)w / imageW, (CGFloat)h / imageH);
    CALayer *tile = g_canvas_tiles[(NSUInteger)(row * g_canvas_tile_cols + col)];
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    tile.contentsRect = interiorRect;
    tile.contents = (__bridge id)image;
    [CATransaction commit];
    CGImageRelease(image);
}

// Brings the tiles touched by the pixel rect up to date with Rust. `wholePage` (or a page size change) resyncs all tiles.
static void canvas_store_refresh(int32_t x0, int32_t y0, int32_t w, int32_t h, BOOL wholePage) {
    int32_t bufW = 0;
    int32_t bufH = 0;
    rust_overlay_get_pixels(&bufW, &bufH);
    if (bufW <= 0 || bufH <= 0) return;
    if (!g_canvas_tiles || bufW != g_canvas_pixels_w || bufH != g_canvas_pixels_h) {
        canvas_tiles_build(bufW, bufH);
        wholePage = YES;
    }
    if (wholePage) {
        x0 = 0;
        y0 = 0;
        w = bufW;
        h = bufH;
    }
    int32_t x1 = clamp_canvas_index(x0 + w, 0, bufW);
    int32_t y1 = clamp_canvas_index(y0 + h, 0, bufH);
    x0 = clamp_canvas_index(x0, 0, bufW);
    y0 = clamp_canvas_index(y0, 0, bufH);
    if (x1 <= x0 || y1 <= y0) return;
    // A changed pixel also sits in the gutter of the neighbouring tiles, so widen the range by the gutter.
    int32_t col0 = clamp_canvas_index(x0 - CANVAS_TILE_GUTTER_PX, 0, bufW - 1) / CANVAS_TILE_PX;
    int32_t col1 = clamp_canvas_index(x1 - 1 + CANVAS_TILE_GUTTER_PX, 0, bufW - 1) / CANVAS_TILE_PX;
    int32_t row0 = clamp_canvas_index(y0 - CANVAS_TILE_GUTTER_PX, 0, bufH - 1) / CANVAS_TILE_PX;
    int32_t row1 = clamp_canvas_index(y1 - 1 + CANVAS_TILE_GUTTER_PX, 0, bufH - 1) / CANVAS_TILE_PX;
    for (int32_t row = row0; row <= row1; row++) {
        for (int32_t col = col0; col <= col1; col++) {
            canvas_tile_present(col, row);
        }
    }
}

@implementation NativeBackgroundWorkspaceView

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
    rust_overlay_get_pixels(&bufW, &bufH);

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
    rust_overlay_get_pixels(&bufW, &bufH);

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

- (void)handleMouseDown:(NSEvent *)event {
    NSPoint loc = [event locationInWindow];
    g_cursor_x = (float)loc.x;
    g_cursor_y = (float)loc.y;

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
        canvas_store_refresh(dx, dy, dw, dh, NO);
    } else {
        canvas_store_refresh(0, 0, 0, 0, YES);
    }
    [g_overlay_view setNeedsDisplay:YES];
}

- (void)handleMouseDragged:(NSEvent *)event {
    NSPoint loc = [event locationInWindow];
    g_cursor_x = (float)loc.x;
    g_cursor_y = (float)loc.y;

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
        canvas_store_refresh(dx, dy, dw, dh, NO);
    } else {
        canvas_store_refresh(0, 0, 0, 0, YES);
    }
    [g_overlay_view setNeedsDisplay:YES];
}

- (void)handleMouseUp:(NSEvent *)event {
    NSPoint loc = [event locationInWindow];
    NSPoint upPoint = [self canvasPointFromWindowPoint:loc];
    rust_record_pen_event(2, (float)loc.x, (float)loc.y, (float)upPoint.x, (float)upPoint.y, (float)[event pressure], (float)[event tilt].x, (float)[event tilt].y, [event timestamp], (float)[self.window backingScaleFactor]);
    g_cursor_x = (float)loc.x;
    g_cursor_y = (float)loc.y;

    if (g_is_drawing) {
        g_is_drawing = NO;
        int32_t ex = 0, ey = 0, ew = 0, eh = 0;
        rust_overlay_end_stroke_dirty(&ex, &ey, &ew, &eh);
        // Whole-page resync once per stroke end: the committed region is not guaranteed to match the dirty rect.
        canvas_store_refresh(0, 0, 0, 0, YES);
        [g_overlay_view setNeedsDisplay:YES];
    }
}

- (void)mouseMoved:(NSEvent *)event {
    NSPoint loc = [event locationInWindow];
    if (NSPointInRect(loc, g_artboard_rect)) {
        float oldX = g_cursor_x;
        float oldY = g_cursor_y;
        g_cursor_x = (float)loc.x;
        g_cursor_y = (float)loc.y;

        float r = rust_overlay_get_diameter() * 0.5f + 4.0f;
        NSRect oldRect = NSMakeRect(oldX - r, oldY - r, r * 2.0f, r * 2.0f);
        NSRect newRect = NSMakeRect(g_cursor_x - r, g_cursor_y - r, r * 2.0f, r * 2.0f);
        [g_overlay_view setNeedsDisplayInRect:NSUnionRect(oldRect, newRect)];
    } else {
        if (g_cursor_x >= 0 || g_cursor_y >= 0) {
            float r = rust_overlay_get_diameter() * 0.5f + 4.0f;
            NSRect oldRect = NSMakeRect(g_cursor_x - r, g_cursor_y - r, r * 2.0f, r * 2.0f);
            g_cursor_x = -100.0f;
            g_cursor_y = -100.0f;
            [g_overlay_view setNeedsDisplayInRect:oldRect];
        }
    }
}

- (void)drawTailPreviewInPaperPath:(NSBezierPath *)paperPath context:(CGContextRef)ctx {
    int32_t rectX = 0;
    int32_t rectY = 0;
    int32_t rectW = 0;
    int32_t rectH = 0;
    const uint8_t *tailPixels = rust_overlay_get_tail_preview(&rectX, &rectY, &rectW, &rectH);
    int32_t bufW = 0;
    int32_t bufH = 0;
    rust_overlay_get_pixels(&bufW, &bufH);
    if (!tailPixels || rectW <= 0 || rectH <= 0 || bufW <= 0 || bufH <= 0) {
        return;
    }

    // Map the canvas rect to artboard space. The view is not flipped, and canvas row 0 is the artboard top edge.
    float scaleX = g_artboard_rect.size.width / (float)bufW;
    float scaleY = g_artboard_rect.size.height / (float)bufH;
    NSRect tailRect = NSMakeRect(g_artboard_rect.origin.x + rectX * scaleX,
                                 g_artboard_rect.origin.y + g_artboard_rect.size.height - (rectY + rectH) * scaleY,
                                 rectW * scaleX,
                                 rectH * scaleY);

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

- (void)drawRect:(NSRect)dirtyRect {
    // Backdrop only. The paper, canvas and cursor overlay are layers, so pan and zoom never repaint this view.
    if (g_is_dark_theme) {
        // Dark theme workbench (#18181b / zinc-900)
        [[NSColor colorWithCalibratedRed:24.0f/255.0f green:24.0f/255.0f blue:27.0f/255.0f alpha:1.0f] setFill];
    } else {
        // Light theme workbench (#e4e4e7 / zinc-200 for clean contrast against white paper)
        [[NSColor colorWithCalibratedRed:228.0f/255.0f green:228.0f/255.0f blue:231.0f/255.0f alpha:1.0f] setFill];
    }
    NSRectFill(dirtyRect);
}

// Release tail and cursor reticle. Drawn by NativeOverlayView, above the paper layer.
- (void)drawOverlayContent:(NSRect)dirtyRect {
    (void)dirtyRect;
    CGContextRef ctx = [[NSGraphicsContext currentContext] CGContext];
    if (!ctx || g_artboard_rect.size.width <= 0 || g_artboard_rect.size.height <= 0) return;

    NSBezierPath *paperPath = [NSBezierPath bezierPathWithRoundedRect:g_artboard_rect xRadius:2.0f yRadius:2.0f];
    int32_t bufferWidth = 0;
    int32_t bufferHeight = 0;
    rust_overlay_get_pixels(&bufferWidth, &bufferHeight);

    // 3.5. Release-tail preview: Rust composites what releasing the pen now would commit, so the
    // tail to the cursor keeps the brush's tip shape, flow, texture and erase mode.
    if (g_is_drawing && g_cursor_x >= 0 && g_cursor_y >= 0) {
        [self drawTailPreviewInPaperPath:paperPath context:ctx];
    }

    // 4. Draw Live Brush Reticle under the pen nib
    if (g_cursor_x >= 0 && g_cursor_y >= 0 && NSPointInRect(NSMakePoint(g_cursor_x, g_cursor_y), g_artboard_rect)) {
        float diameter = rust_overlay_get_diameter();
        bool sizeDyn = rust_overlay_get_size_dynamics();
        float scaleX = (bufferWidth > 0 && g_artboard_rect.size.width > 0) ? (g_artboard_rect.size.width / (float)bufferWidth) : 1.0f;
        float effectiveRadius = (diameter * 0.5f) * scaleX;
        if (sizeDyn && g_last_pressure > 0.001f) {
            effectiveRadius *= fmaxf(0.08f, g_last_pressure);
        }
        effectiveRadius = fmaxf(effectiveRadius, 2.0f);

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

@end

// Transparent layer-backed view above the paper. It never takes clicks: the workspace view keeps all input.
@interface NativeOverlayView : NSView
@end

@implementation NativeOverlayView
- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        [self setWantsLayer:YES];
    }
    return self;
}

- (BOOL)isOpaque {
    return NO;
}

- (NSView *)hitTest:(NSPoint)point {
    (void)point;
    return nil;
}

- (void)drawRect:(NSRect)dirtyRect {
    [g_active_workspace_view drawOverlayContent:dirtyRect];
}
@end

void set_native_overlay_modal_open(bool is_open) {
    g_modal_open = is_open;
}

void set_native_overlay_pan_active(bool is_panning) {
    g_pan_active = is_panning;
}

void trigger_native_overlay_repaint(void) {
    if (g_active_workspace_view) {
        dispatch_async(dispatch_get_main_queue(), ^{
            canvas_store_refresh(0, 0, 0, 0, YES);
            [g_overlay_view setNeedsDisplay:YES];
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
        NSRect previousRect = g_artboard_rect;
        g_artboard_rect = NSMakeRect(x, winH - y - height, width, height);
        // Pan and zoom move only the paper layer. Pixels are copied here only if none exist yet.
        paper_layer_set_frame(g_artboard_rect, [window backingScaleFactor]);
        if (!g_canvas_tiles) canvas_store_refresh(0, 0, 0, 0, YES);
        // The reticle and tail are drawn in window space: repaint the overlay only when it would move or resize.
        if (!NSEqualRects(previousRect, g_artboard_rect) && (g_cursor_x >= 0 || g_is_drawing)) {
            [g_overlay_view setNeedsDisplay:YES];
        }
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
        NSWindow *window = [g_active_workspace_view window];
        if (!window) return;
        float winH = (float)window.contentView.bounds.size.height;

        const float *r = (const float *)[data bytes];
        g_ui_blocking_count = safeCount;
        for (uint32_t i = 0; i < safeCount; i++) {
            float rx = r[i * 4 + 0];
            float ry = r[i * 4 + 1];
            float rw = r[i * 4 + 2];
            float rh = r[i * 4 + 3];
            // Convert Web top-left coords to Cocoa bottom-left coords:
            g_ui_blocking_rects[i] = NSMakeRect(rx, winH - ry - rh, rw, rh);
        }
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
            paper_layer_apply_style();
            [g_active_workspace_view setNeedsDisplay:YES];
            [g_overlay_view setNeedsDisplay:YES];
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
            install_canvas_layers(workspaceView);
            NativeOverlayView *overlayView = [[NativeOverlayView alloc] initWithFrame:workspaceView.bounds];
            overlayView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
            [workspaceView addSubview:overlayView];
            g_overlay_view = overlayView;

            // Ensure WKWebView transparent background so native canvas & backdrop show through
            @try {
                if ([webView respondsToSelector:@selector(setValue:forKey:)]) {
                    [webView setValue:@NO forKey:@"drawsBackground"];
                }
                if ([webView respondsToSelector:@selector(setUnderPageBackgroundColor:)]) {
                    [(id)webView performSelector:@selector(setUnderPageBackgroundColor:) withObject:[NSColor clearColor]];
                }
            } @catch (id ex) {}

            // Immediate initial repaint to paint workspace theme backdrop right on launch
            [workspaceView setNeedsDisplay:YES];
            [contentView setNeedsDisplay:YES];
            dispatch_async(dispatch_get_main_queue(), ^{
                if (g_active_workspace_view) {
                    [g_overlay_view setNeedsDisplay:YES];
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

                        // Hover tracking for brush reticle
                        if ([event type] == NSEventTypeMouseMoved || (!g_is_drawing && [event type] == NSEventTypeTabletPoint)) {
                            if (NSPointInRect(loc, g_artboard_rect)) {
                                g_cursor_x = (float)loc.x;
                                g_cursor_y = (float)loc.y;
                                [g_overlay_view setNeedsDisplay:YES];
                            } else if (g_cursor_x >= 0) {
                                g_cursor_x = -100.0f;
                                g_cursor_y = -100.0f;
                                [g_overlay_view setNeedsDisplay:YES];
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
