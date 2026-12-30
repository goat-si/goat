/** Clicking transcript text can leave focus on the body.
 * Claim tab shortcuts only while bot tabs are present and focus stays in chat or on the document. */
export function isBotChatFocused(
  target: EventTarget | null = typeof document === "undefined" ? null : document.activeElement,
): boolean {
  if (typeof Element === "undefined" || !(target instanceof Element)) return false;
  const doc = target.ownerDocument;
  if (doc.querySelector("[data-bot-chat-tabs]") === null) return false;
  if (target.closest("[data-bot-chat-column], [data-bot-chat-tabs]") !== null) return true;
  return target === doc.body || target === doc.documentElement;
}
