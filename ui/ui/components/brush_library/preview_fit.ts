/**
 * The width the preview is drawn at: the wanted width, or the space the row has when that is less (narrow popovers).
 * Before the first measurement (no space yet) the wanted width is used.
 */
export const fittedPreviewWidth = (cssWidth: number, availableWidth: number): number =>
  availableWidth > 0 ? Math.min(cssWidth, Math.floor(availableWidth)) : cssWidth;

