let latest = 0;

/** Focuses a pane's content, then checks on the next frame that the keyboard arrived. A pane without a composer or a live
 * terminal (its machine is offline) takes it on its first button, so typing never stays behind in the pane left. Only the
 * last call checks: a second move in the same frame must not be pulled back by the first. */
export function focusInto(pane: () => Element | null, focusContent: () => void): void {
  const call = ++latest;
  focusContent();
  requestAnimationFrame(() => {
    if (call !== latest) return;
    const at = pane();
    if (at === null || at.contains(document.activeElement)) return;
    at.querySelector<HTMLElement>("input, button:not(:disabled, [aria-disabled='true'])")?.focus({ preventScroll: true });
  });
}
