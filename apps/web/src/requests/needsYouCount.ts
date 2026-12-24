// The needs-you count (bell, docs/structure/71 §5 and owner decisions O-1..O-3): every item waiting on the person across
// all cards, bot threads and archived threads included (an archived thread's open item stays until closed): open
// asks (card.openAsks: engine and agent requests, sign-in included) plus open resends (card.openResends, lane C
// f37c512: an unconfirmed message to resend or drop, O-2, always the person's). Both are omitted when 0; a card that
// waits on the person without either (an older host, the demo host) counts one, unless what it waits on is a usage
// limit, which shows in the bot's needs-you strip only and is never counted (docs/structure/71 §1).
// O-1 (a child's ask goes to its parent first while that parent's wake is live and it may answer, and is not counted
// then): the card's openAsks still holds such an ask, so the card sum alone over-counts. The host's person inbox
// (SubscribeInbox) marks each item `counted` (host bot/decisions.rs: open, routed to the person, not a usage limit) and
// its push badge counts exactly those (push/doorbell.rs). Once that feed has loaded it decides this machine's threads
// (N-0): every surface that shows the total (rail bell, dock badge, tray) counts its counted local items. The dock badge
// alone narrows that to the person's own threads with "Only my agents" (notifications/needsYouBadge.ts). Threads it
// could not read (feed.unreadable; all unlisted ones when that list was cut short) keep their card count, and so does
// every remote card: the host turns a reachable remote card into one item whatever its openAsks
// (decisions.rs remote_inbox_items) and knows no routing for it. Before the feed loads, or on a host without it, the
// card sum stands.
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

/** What the host's loaded person inbox says: its counted items and the threads it lists. Null before it loads. */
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

/** One card's share of the total: all of cardNeedsYouCount without a loaded inbox; with one, a remote card or a local
 * one the inbox could not read (a local card it read is counted from its items instead). */
export function cardTotalShare(card: ThreadCard, tally: InboxTally | null): number {
  if (tally === null || card.machine != null) return cardNeedsYouCount(card);
  if (tally.unreadable.has(card.id) || (tally.unreadableCut && !tally.listed.has(card.id))) return cardNeedsYouCount(card);
  return 0;
}

/** The needs-you total (bell, dock badge, tray). */
export function needsYouCount(cards: Iterable<ThreadCard>, feed?: CountableInbox): number {
  const tally = inboxTally(feed);
  let n = tally?.counted ?? 0;
  for (const c of cards) n += cardTotalShare(c, tally);
  return n;
}
