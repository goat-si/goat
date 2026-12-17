import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { ThreadView } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";

/** Leading whitespace makes a provider slash token literal, so preserve it on send. */
export function trimComposerMessage(text: string): string {
  return /^\s+\/compact(?:[ \t\r\n]|$)/i.test(text) ? text.trimEnd() : text.trim();
}

/**
 * Whether the host runs this text as a native compaction on this driver (goat2-engine-api
 * classify_input): Pi, OmO and mhc accept leading whitespace and match case; every other driver takes
 * Codex's rule, a case-insensitive "/compact" at the very start.
 */
export function isCompactCommand(text: string, driver?: string | null): boolean {
  if (driver === "pi" || driver === "omo" || driver === "mhc") return /^\s*\/compact(?:\s|$)/.test(text);
  return /^\/compact(?:[ \t\r\n]|$)/i.test(text);
}

export function isPlainCompactCommand(text: string, attachments: readonly unknown[], contextRecords: readonly unknown[], driver?: string | null): boolean {
  return isCompactCommand(text, driver) && attachments.length === 0 && contextRecords.length === 0;
}

/**
 * The host's durable delivery projection decides. A host that sends none (older than the
 * projection) or does not know still proved delivery when the engine echoed a non-compact user
 * message, as the host fold counts it (v1 ChatView.logic.ts:1056-1068 looks at the same items);
 * accepted or cancelled queue entries never count.
 */
export function hasCompactableConversation(view: ThreadView | null | undefined, card: ThreadCard | null): boolean {
  if (!view || !card) return false;
  if (card.hasDeliveredConversation !== undefined) return card.hasDeliveredConversation === true;
  let start = 0;
  for (let i = view.lines.length - 1; i >= 0; i -= 1) {
    if (view.lines[i]?.type === "session.cleared") {
      start = i + 1;
      break;
    }
  }
  return view.lines.slice(start).some((line) => line.type === "item.completed" && isKnownTurnItem(line.item)
    && line.item.type === "user_message" && (!isCompactCommand(line.item.text) || line.item.attachments.length > 0));
}
