/** Key events from rows inside the shadow root target the file tree host. */
export function isFileViewFocused(
  target: EventTarget | null = typeof document === "undefined" ? null : document.activeElement,
): boolean {
  return (
    typeof Element !== "undefined" &&
    target instanceof Element &&
    target.closest("[data-file-view], [data-file-browser-panel]") !== null
  );
}

/** Focus inside the Files panel tree, its search field and header included. */
export function isFileTreeFocused(
  target: EventTarget | null = typeof document === "undefined" ? null : document.activeElement,
): boolean {
  return (
    typeof Element !== "undefined" &&
    target instanceof Element &&
    target.closest("[data-file-browser-panel]") !== null
  );
}
