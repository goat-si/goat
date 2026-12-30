// Jumping from a quote to its message: scroll the virtual list to the row, then tint it briefly.
import type { LegendListRef } from "@legendapp/list/react";
import type { MessagesTimelineRow } from "../components/chat/MessagesTimeline.logic.ts";
import type { QuotedMessageView } from "@goat2/contracts";
import { quoteExcerpt } from "@goat2/client/quoted-reply";
import type { TimelineEntry } from "../session-logic.ts";
import { userMessageIdForRequest } from "@goat2/client/bot-notify-dedup";
import { prefersReducedMotion } from "../lib/reducedMotion.ts";

const TINT_MS = 1600;
/** Frames to wait for the row after the scroll ended: the list draws a far row late. */
const WAIT_FRAMES = 30;

/** The host's names for the message in row messageId, for a quote of it. */
export function quotedRow(entries: readonly TimelineEntry[], messageId: string, threadId: string): { readonly messageId: string; readonly sourceThreadId?: string } {
  const entry = entries.find((e) => e.kind === "message" && e.message.id === messageId);
  if (entry?.kind !== "message") return { messageId };
  const source = entry.projectedItem?.item.threadId;
  return { messageId: entry.message.hostMessageId ?? messageId, ...(source && source !== threadId ? { sourceThreadId: source } : {}) };
}

const WORKFLOW_CARD = "workflow-card:";

/** The card of a workflow, named the way a quote names its message, for the same jump. */
export const workflowCardQuote = (taskId: string): QuotedMessageView => ({ excerpt: "", messageId: `${WORKFLOW_CARD}${taskId}` });

const letters = (text: string): string => text.replace(/[^\p{L}\p{N}]/gu, "");

/** The row of the message a quote names; -1 when there is none, or when several runs of an old log use its id and the quoted
 * words do not tell which is meant. */
export function quotedRowIndex(rows: readonly MessagesTimelineRow[], quote: QuotedMessageView, threadId: string | undefined): number {
  const id = quote.messageId;
  if (id === undefined || quote.sourceMachineId !== undefined) return -1;
  if (id.startsWith(WORKFLOW_CARD)) {
    const taskId = id.slice(WORKFLOW_CARD.length);
    return rows.findLastIndex((row) => row.kind === "event" && row.projectedItem.item.type === "subagent" && row.projectedItem.item.subagentId === taskId);
  }
  const source = quote.sourceThreadId;
  const folded = rows.findIndex((row) => row.kind === "bot-work" && row.results.some((result) => result.messageId === id));
  if (folded >= 0) return folded;
  const found = rows.flatMap((row, index) => {
    if (row.kind !== "message") return [];
    const { message, projectedItem } = row;
    // A quote made right after sending names the message by its request.
    const names = [message.hostMessageId, message.id, projectedItem?.item.id].includes(id) || message.id === userMessageIdForRequest(id);
    const holder = projectedItem?.item.threadId;
    return names && (source === undefined || source === threadId || holder === undefined || holder === source) ? [{ index, message }] : [];
  });
  if (found.length < 2) return found[0]?.index ?? -1;
  const selected = letters(quote.selectedText ?? "");
  const [only, another] = found.filter(({ message }) => (selected ? letters(message.text).includes(selected) : quoteExcerpt(message.text) === quote.excerpt));
  return only && !another ? only.index : -1;
}

/** False when the message has no row now: not loaded, gone, or folded away. */
export function revealMessage(input: {
  readonly rows: readonly MessagesTimelineRow[];
  readonly quote: QuotedMessageView;
  readonly threadId: string | undefined;
  readonly list: LegendListRef | null;
  readonly container: HTMLElement | null;
  readonly onNavigate: () => void;
  readonly viewOffset: number;
}): boolean {
  const index = quotedRowIndex(input.rows, input.quote, input.threadId);
  const row = input.rows[index];
  if (!row || !input.list) return false;
  input.onNavigate();
  const { container } = input;
  const settled = input.list.scrollToIndex({ index, animated: !prefersReducedMotion(), viewOffset: input.viewOffset });
  void Promise.resolve(settled).then(() => tintRow(container, row.id, WAIT_FRAMES));
  return true;
}

function tintRow(container: HTMLElement | null, rowId: string, frames: number): void {
  const row = [...(container?.querySelectorAll<HTMLElement>("[data-timeline-row-id]") ?? [])].find((el) => el.dataset["timelineRowId"] === rowId);
  if (!row) {
    if (container && frames > 0) requestAnimationFrame(() => tintRow(container, rowId, frames - 1));
    return;
  }
  const tint = "color-mix(in srgb, var(--foreground) 8%, transparent)";
  row.animate([{ backgroundColor: tint }, { backgroundColor: tint, offset: 0.6 }, { backgroundColor: "transparent" }], { duration: TINT_MS, easing: "ease-out" });
}
