/** Never fall back to a different pane if the focused thread cannot change modes. */
export function persistenceTarget(opener: Element | null | undefined): HTMLButtonElement | null {
  const pane = opener?.closest("[data-thread-main]");
  const button = pane?.querySelector<HTMLButtonElement>('button[data-persistence-toggle="composer"]');
  if (!button?.isConnected || button.disabled || button.closest("[hidden]")) return null;
  return button;
}
