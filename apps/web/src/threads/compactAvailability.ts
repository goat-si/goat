import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { ThreadView } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";

/** Leading whitespace makes a provider slash token literal, so preserve it on send. */
export function trimComposerMessage(text: string): string {
  return /^\s+\/compact(?:[ \t\r\n]|$)/i.test(text) ? text.trimEnd() : text.trim();
}

export function isCompactCommand(text: string): boolean {
  return /^\/compact(?:[ \t\r\n]|$)/i.test(text);
}

/** v1 ChatView.logic.ts:1056-1068: a bare compact alone is not a conversation. */
export function hasCompactableConversation(view: ThreadView | null | undefined, card: ThreadCard | null): boolean {
  if (!view || !card) return false;
  return view.lines.some((line) => (line.type === "input.accepted"
    && (!isCompactCommand(line.text) || (line.attachments?.length ?? 0) > 0))
    || (line.type === "item.completed" && isKnownTurnItem(line.item)
    && line.item.type === "user_message"
    && (!isCompactCommand(line.item.text) || line.item.attachments.length > 0)))
    || (view.hasOlder && card.latestUserMessageAt !== undefined);
}
