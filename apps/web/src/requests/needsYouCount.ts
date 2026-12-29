// Include archived and bot threads. Prefer the loaded inbox's counted local items because openAsks includes
// requests still routed to a parent agent. Keep card totals for unreadable threads and remote machines,
// where the inbox collapses multiple requests into one item (decisions.rs remote_inbox_items).
import type { InboxFeed } from "@goat2/client";
import type { ThreadCard } from "../host/wire.ts";
import { isFailedStartHold } from "../host/cardSelectors.ts";

/** Items one card has waiting on the person. A run that could not start is a failed run, not an item (failed-marks.md). */
export function cardNeedsYouCount(c: Pick<ThreadCard, "openAsks" | "openResends" | "needsYou" | "status"> & Partial<Pick<ThreadCard, "latestRunOutcome" | "activeRunId">>): number {
  if (isFailedStartHold(c)) return 0;
  const n = (c.openAsks ?? 0) + (c.openResends ?? 0);
  if (n > 0) return n;
  return (c.needsYou || c.status === "needs_you") && c.needsYou?.kind !== "usage_limit" ? 1 : 0;
}

export interface InboxTally {
  readonly counted: number;
  readonly listed: ReadonlySet<string>;
  readonly unreadable: ReadonlySet<string>;
  /** The host left some unreadable thread ids out of its list: every local thread the feed does not list may be one. */
  readonly unreadableCut: boolean;
}

export type CountableInbox = (Pick<InboxFeed, "loaded" | "items"> & Partial<Pick<InboxFeed, "unreadable">>) | null | undefined;

export function inboxTally(feed: CountableInbox): InboxTally | null {
  if (!feed?.loaded) return null;
  let counted = 0;
  const listed = new Set<string>();
  for (const item of feed.items) {
    if (item.machine) continue;
    if (item.counted) counted += 1;
    const threadId = item.from.threadId || item.dock?.threadId || item.pending?.threadId;
    if (threadId) listed.add(threadId);
  }
  const ids = feed.unreadable?.threadIds ?? [];
  return { counted, listed, unreadable: new Set(ids), unreadableCut: (feed.unreadable?.total ?? 0) > ids.length };
}

/** Use card counts before the inbox loads and for any threads it cannot count reliably. */
export function cardTotalShare(card: ThreadCard, tally: InboxTally | null): number {
  if (tally === null || card.machine != null) return cardNeedsYouCount(card);
  if (tally.unreadable.has(card.id) || (tally.unreadableCut && !tally.listed.has(card.id))) return cardNeedsYouCount(card);
  return 0;
}

export function needsYouCount(cards: Iterable<ThreadCard>, feed?: CountableInbox): number {
  const tally = inboxTally(feed);
  let n = tally?.counted ?? 0;
  for (const c of cards) n += cardTotalShare(c, tally);
  return n;
}
