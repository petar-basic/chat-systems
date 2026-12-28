export function windowInUse(): boolean {
  return document.visibilityState === 'visible' && document.hasFocus();
}
