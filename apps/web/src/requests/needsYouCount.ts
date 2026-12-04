// The needs-you count (bell, docs/structure/71 §5 and owner decisions O-1..O-3): every item waiting on the person across
// all cards, bot threads and archived threads included (an archived thread's open item stays until closed): open
// asks (card.openAsks: engine and agent requests, sign-in included) plus open resends (card.openResends, lane C
// f37c512: an unconfirmed message to resend or drop, O-2, always the person's). Both are omitted when 0; a card that
// waits on the person without either (an older host, the demo host) counts one, unless what it waits on is a usage
// limit, which shows in the bot's needs-you strip only and is never counted (docs/structure/71 §1).
// O-1 (a child's ask goes to its parent first while that parent's wake is live and it may answer, and is not counted
// then) needs per-item routing from the host (docs/structure/71 gap I-9); today the host routes every child ask to the
// person at once, so every open ask counts.
import type { ThreadCard } from "../host/wire.ts";
import { isFailedStartHold } from "../host/cardSelectors.ts";

/** Items one card has waiting on the person. A run that could not start is a failed run, not an item (failed-marks.md). */
export function cardNeedsYouCount(c: Pick<ThreadCard, "openAsks" | "openResends" | "needsYou" | "status"> & Partial<Pick<ThreadCard, "latestRunOutcome" | "activeRunId">>): number {
  if (isFailedStartHold(c)) return 0;
  const n = (c.openAsks ?? 0) + (c.openResends ?? 0);
  if (n > 0) return n;
  return (c.needsYou || c.status === "needs_you") && c.needsYou?.kind !== "usage_limit" ? 1 : 0;
}

export function needsYouCount(cards: Iterable<ThreadCard>): number {
  let n = 0;
  for (const c of cards) n += cardNeedsYouCount(c);
  return n;
}
