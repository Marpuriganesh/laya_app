// Standalone check for ui_blocking_rects.h. Run by ui/ui/hooks/__tests__/nativeInputMask.test.ts (vitest) via cc.
#include <stdio.h>
#include <stdlib.h>
#include "../ui_blocking_rects.h"

static int failures = 0;

#define CHECK(cond, label)                                  \
    do {                                                    \
        if (!(cond)) {                                      \
            printf("FAIL: %s\n", label);                    \
            failures++;                                     \
        }                                                   \
    } while (0)

int main(void) {
    // Panel at web left=100 top=50 size 200x100 in a 400pt tall window: Cocoa y range [250, 350).
    const float panel[4] = {100, 50, 200, 100};
    const float winH = 400;
    CHECK(ui_web_rect_contains_point(panel, 150, 300, winH), "centre inside");
    CHECK(ui_web_rect_contains_point(panel, 100, 250, winH), "bottom-left corner inclusive");
    CHECK(!ui_web_rect_contains_point(panel, 300, 300, winH), "right edge exclusive");
    CHECK(!ui_web_rect_contains_point(panel, 150, 350, winH), "top edge exclusive");
    CHECK(!ui_web_rect_contains_point(panel, 150, 200, winH), "below panel is outside");
    CHECK(!ui_web_rect_contains_point(panel, 50, 300, winH), "left of panel is outside");

    // Same web rect after the window grows to 600pt: a top-anchored panel must follow the top edge, not stay put.
    CHECK(!ui_web_rect_contains_point(panel, 150, 300, 600), "stale Cocoa y is not used after resize");
    CHECK(ui_web_rect_contains_point(panel, 150, 500, 600), "panel follows window height");

    // Zero-size and negative-size rects contain nothing.
    const float empty[4] = {10, 10, 0, 0};
    const float negative[4] = {10, 10, -20, -20};
    CHECK(!ui_web_rect_contains_point(empty, 10, 380, winH), "zero size contains nothing");
    CHECK(!ui_web_rect_contains_point(negative, 5, 380, winH), "negative size contains nothing");

    // Multiple rects: the point hits the second one only.
    const float rects[8] = {0, 0, 10, 10, 100, 50, 200, 100};
    CHECK(ui_web_rects_contain_point(rects, 2, 150, 300, winH), "second rect hit");
    CHECK(!ui_web_rects_contain_point(rects, 2, 150, 100, winH), "no rect hit");
    CHECK(!ui_web_rects_contain_point(rects, 0, 150, 300, winH), "zero count hits nothing");

    if (failures) {
        printf("%d failure(s)\n", failures);
        return EXIT_FAILURE;
    }
    printf("ui_blocking_rects: all checks passed\n");
    return EXIT_SUCCESS;
}
