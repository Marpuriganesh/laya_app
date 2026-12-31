/**
 * Cmd+W / Ctrl+W inside the Brush Studio modal. An open studio is cancelled first: its opening brush
 * is restored, then it closes. The studio is the only thing this shortcut closes, never the app window.
 */
export interface StudioCancelRef {
  current: (() => void) | null;
}

export function handleStudioCloseShortcut(cancelRef: StudioCancelRef, onClose: () => void): void {
  if (cancelRef.current) {
    cancelRef.current();
  } else {
    onClose();
  }
}
