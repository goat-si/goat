/**
 * Focus in a bot chat that shows its chat tabs (#6310): the tab bar, transcript or composer (Workspace's
 * [data-bot-chat-column], or the tab bar above a Hub chat that is still loading), or no focused element at all while
 * that chat is on screen (a click on the transcript's text leaves focus on the body). The right panel, a split pane
 * and dialogs are outside it. Without a tab bar (a host without bot chat tabs) the tab keys stay with their global
 * commands. Keybinding rules read it as the botChatFocus context.
 */
export function isBotChatFocused(
  target: EventTarget | null = typeof document === "undefined" ? null : document.activeElement,
): boolean {
  if (typeof Element === "undefined" || !(target instanceof Element)) return false;
  const doc = target.ownerDocument;
  if (doc.querySelector("[data-bot-chat-tabs]") === null) return false;
  if (target.closest("[data-bot-chat-column], [data-bot-chat-tabs]") !== null) return true;
  return target === doc.body || target === doc.documentElement;
}
