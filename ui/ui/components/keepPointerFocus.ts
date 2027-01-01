import type { MouseEvent } from "react";

/**
 * Stops a pointer press from moving keyboard focus onto the control. Browsers focus a
 * button or slider on mousedown; left alone, the focus ring stays after the pointer is
 * used and later keys (Delete, arrows) show it. Tab and Enter/Space on a focused control
 * still work, since only the mouse focus step is cancelled.
 */
export function preventMouseFocus(event: MouseEvent): void {
  event.preventDefault();
}
