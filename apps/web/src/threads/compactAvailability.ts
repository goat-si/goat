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

export function isPlainCompactCommand(text: string, attachments: readonly unknown[], contextRecords: readonly unknown[]): boolean {
  return isCompactCommand(text) && attachments.length === 0 && contextRecords.length === 0;
}

/** v1 ChatView.logic.ts:1056-1068: a bare compact alone is not a conversation. */
export function hasCompactableConversation(view: ThreadView | null | undefined, card: ThreadCard | null): boolean {
  if (!view || !card) return false;
  const inputs = new Map<string, { text: string; attachments: readonly unknown[]; contextRecords: readonly unknown[] }>();
  let cancelledOutsideWindow = false;
  for (const line of view.lines) {
    if (line.type === "input.accepted") {
      inputs.set(line.inputId, { text: line.text, attachments: line.attachments ?? [], contextRecords: line.contextRecords ?? [] });
    } else if (line.type === "input.changed") {
      const input = inputs.get(line.inputId);
      if (line.cancelled) {
        if (!input) cancelledOutsideWindow = true;
        inputs.delete(line.inputId);
      }
      else if (input && line.text !== undefined) inputs.set(line.inputId, { ...input, text: line.text, contextRecords: [] });
    } else if (line.type === "item.completed" && isKnownTurnItem(line.item)
      && line.item.type === "user_message" && !isPlainCompactCommand(line.item.text, line.item.attachments, [])) {
      return true;
    }
  }
  if ([...inputs.values()].some((input) => !isPlainCompactCommand(input.text, input.attachments, input.contextRecords))) return true;
  // The timestamp also includes cancelled inputs. Only use it as a hint for history outside
  // this window, never for an input whose cancellation is visible in the window.
  const oldest = view.lines[0]?.at;
  return Boolean(!cancelledOutsideWindow && view.hasOlder && card.latestUserMessageAt && (!oldest || card.latestUserMessageAt < oldest));
}
