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

/** Only the host's durable delivery projection proves that a conversation reached the engine. */
export function hasCompactableConversation(view: ThreadView | null | undefined, card: ThreadCard | null): boolean {
  return Boolean(view && card?.hasDeliveredConversation === true);
}
