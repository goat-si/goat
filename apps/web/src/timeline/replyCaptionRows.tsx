// S5c-C2: a caption row under a bot reply (what it ran on, run.accepted.actualExecution), drawn through the same
// html-render slot the outbox status rows use (outboxTimeline.tsx), so the lifted v1 timeline stays unchanged.
import type { ReactNode } from "react";
import type { MessagesTimelineRow } from "../components/chat/MessagesTimeline.logic.ts";

export const REPLY_CAPTION_PREFIX = "reply-caption:";

/** V1ThreadTimeline's S5c-C2 prop: a caption under bot replies (what each ran on), by assistant message id. */
export interface ReplyCaptionProps {
  readonly replyCaptions?: ReadonlyMap<string, ReactNode> | undefined;
}

/** Puts each caption right after its assistant message (and after that message's meta row when one follows). */
export function insertReplyCaptionRows(rows: MessagesTimelineRow[], captions: ReadonlyMap<string, ReactNode> | undefined): MessagesTimelineRow[] {
  if (!captions || captions.size === 0) return rows;
  const next: MessagesTimelineRow[] = [];
  let pending: { id: string; createdAt: string } | null = null;
  const flush = () => {
    if (!pending) return;
    const attachmentId = REPLY_CAPTION_PREFIX + pending.id;
    next.push({ kind: "html-render", id: attachmentId, createdAt: pending.createdAt, htmlRender: { attachmentId, title: "", height: 20 } } as MessagesTimelineRow);
    pending = null;
  };
  for (const row of rows) {
    const metaOfPending = pending !== null && row.kind === "assistant-meta" && row.message.id === pending.id;
    if (!metaOfPending) flush();
    next.push(row);
    if (row.kind === "message" && row.message.role === "assistant" && captions.has(row.message.id)) pending = { id: row.message.id, createdAt: row.createdAt };
  }
  flush();
  return next;
}

/** The caption for an html-render row this module inserted; undefined for any other row. */
export function replyCaptionFor(attachmentId: string, captions: ReadonlyMap<string, ReactNode> | undefined): ReactNode | undefined {
  if (!captions || !attachmentId.startsWith(REPLY_CAPTION_PREFIX)) return undefined;
  return captions.get(attachmentId.slice(REPLY_CAPTION_PREFIX.length)) ?? null;
}

type RowsFilter = (rows: MessagesTimelineRow[]) => MessagesTimelineRow[];
const NO_BASE_FILTER = {};
const replyCaptionFilterCache = new WeakMap<
  object,
  WeakMap<ReadonlyMap<string, ReactNode>, RowsFilter>
>();

/** The timeline's rows filter with caption rows added after it; memoized on (filter, captions) identity. */
export function withReplyCaptionRows(
  filter: RowsFilter | undefined,
  captions: ReadonlyMap<string, ReactNode> | undefined,
): RowsFilter | undefined {
  if (!captions || captions.size === 0) return filter;
  const baseKey: object = filter ?? NO_BASE_FILTER;
  let byCaptions = replyCaptionFilterCache.get(baseKey);
  const hit = byCaptions?.get(captions);
  if (hit !== undefined) return hit;
  const wrapped: RowsFilter = (rows) => insertReplyCaptionRows(filter ? filter(rows) : rows, captions);
  if (!byCaptions) {
    byCaptions = new WeakMap();
    replyCaptionFilterCache.set(baseKey, byCaptions);
  }
  byCaptions.set(captions, wrapped);
  return wrapped;
}
