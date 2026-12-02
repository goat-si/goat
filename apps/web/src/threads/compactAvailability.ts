import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { ThreadView } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";

/** v1 ChatView.logic.ts:1056-1068: a bare compact alone is not a conversation. */
export function hasCompactableConversation(view: ThreadView | null | undefined, card: ThreadCard | null): boolean {
  if (!view || !card) return false;
  return view.lines.some((line) => line.type === "item.completed" && isKnownTurnItem(line.item)
    && line.item.type === "user_message"
    && (line.item.text.trim().toLowerCase() !== "/compact" || line.item.attachments.length > 0))
    || (view.hasOlder && card.latestUserMessageAt !== undefined);
}
