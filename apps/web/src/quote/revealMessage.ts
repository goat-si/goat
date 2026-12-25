// Jumping from a quote to its message: scroll the virtual list to the row, then tint it briefly.
import type { LegendListRef } from "@legendapp/list/react";
import type { MessagesTimelineRow } from "../components/chat/MessagesTimeline.logic.ts";
import type { LogLine } from "../host/wire.ts";
import { userMessageIdForRequest } from "../host/botNotifyDedup.ts";
import { prefersReducedMotion } from "../lib/reducedMotion.ts";

const TINT_MS = 1600;
/** Frames to wait for the row after the scroll ended: the list draws a far row late. */
const WAIT_FRAMES = 30;

/** The timeline's id of a message the host names: a person's message is drawn under its request id. */
export function timelineMessageId(lines: readonly LogLine[], hostId: string): string {
  const input = lines.find((line) => line.type === "input.accepted" && line.inputId === hostId);
  return input?.type === "input.accepted" && input.clientRequestId ? userMessageIdForRequest(input.clientRequestId) : hostId;
}

/** The host's id of a person's message in the timeline; undefined when its log line is not loaded. */
export function hostInputId(lines: readonly LogLine[], timelineId: string): string | undefined {
  for (const line of lines) {
    if (line.type !== "input.accepted") continue;
    if (line.inputId === timelineId || (line.clientRequestId && userMessageIdForRequest(line.clientRequestId) === timelineId)) return line.inputId;
  }
  return undefined;
}

export function messageRowIndex(rows: readonly MessagesTimelineRow[], messageId: string): number {
  return rows.findIndex((row) => row.kind === "message" && (row.message.id === messageId || row.projectedItem?.item.id === messageId));
}

/** False when the message has no row now: not loaded, gone, or folded away. */
export function revealMessage(input: {
  readonly rows: readonly MessagesTimelineRow[];
  readonly messageId: string;
  readonly list: LegendListRef | null;
  readonly container: HTMLElement | null;
  readonly onNavigate: () => void;
  readonly viewOffset: number;
}): boolean {
  const index = messageRowIndex(input.rows, input.messageId);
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
