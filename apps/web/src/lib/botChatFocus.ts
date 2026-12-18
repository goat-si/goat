/**
 * Focus in the bot chat (#6310): its tab bar, transcript or composer (Workspace's [data-bot-chat-column]), or no
 * focused element at all while the bot chat is on screen (a click on the transcript's text leaves focus on the body).
 * The right panel, a split pane and dialogs are outside it. Keybinding rules read it as the botChatFocus context.
 */
export function isBotChatFocused(
  target: EventTarget | null = typeof document === "undefined" ? null : document.activeElement,
): boolean {
  if (typeof Element === "undefined" || !(target instanceof Element)) return false;
  if (target.closest("[data-bot-chat-column]") !== null) return true;
  const doc = target.ownerDocument;
  return (target === doc.body || target === doc.documentElement) && doc.querySelector("[data-bot-chat-column]") !== null;
}
