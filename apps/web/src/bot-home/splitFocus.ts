/** Restore focus to the opener, its originating message, or the main composer. */
export function restoreSplitFocus(messageId: string | null): void {
  const opener = document.querySelector<HTMLElement>('[data-split-opener]');
  if (opener?.isConnected) {
    opener.focus();
    if (document.activeElement === opener) return;
  }
  const row = messageId === null ? null : Array.from(document.querySelectorAll<HTMLElement>('[data-bot-timeline] [data-message-id]')).find((item) => item.dataset.messageId === messageId);
  if (row) {
    const prior = row.getAttribute("tabindex");
    if (prior === null) row.tabIndex = -1;
    row.focus();
    if (prior === null) row.removeAttribute("tabindex");
    if (document.activeElement === row) return;
  }
  document.querySelector<HTMLElement>('[data-split-main] [data-testid="composer-editor"]')?.focus();
}
