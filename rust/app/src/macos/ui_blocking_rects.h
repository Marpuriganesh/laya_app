#ifndef UI_BLOCKING_RECTS_H
#define UI_BLOCKING_RECTS_H

#include <stdbool.h>
#include <stdint.h>

// Hit test for UI rects pushed from the web side. A web rect is [left, top, width, height] in window points with y
// pointing down. Cocoa points have y pointing up, and the window content height is winH. Rects are stored in web
// coordinates and converted here, at test time, so a window resize cannot leave them in stale Cocoa coordinates.
// The edges match NSPointInRect: left and bottom inclusive, right and top exclusive.
static inline bool ui_web_rect_contains_point(const float *rect, float x, float y, float winH) {
    float bottom = winH - rect[1] - rect[3];
    return x >= rect[0] && x < rect[0] + rect[2] && y >= bottom && y < bottom + rect[3];
}

// `rects` holds `count` web rects, four floats each.
static inline bool ui_web_rects_contain_point(const float *rects, uint32_t count, float x, float y, float winH) {
    for (uint32_t i = 0; i < count; i++) {
        if (ui_web_rect_contains_point(rects + i * 4, x, y, winH)) return true;
    }
    return false;
}

#endif // UI_BLOCKING_RECTS_H
