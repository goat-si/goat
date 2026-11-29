// The needs-you count (bell, structure/71 §5 and owner decisions O-1..O-3): every item waiting on the person across
// all cards, bot threads and archived threads included (an archived thread's open item stays until closed): open
// asks (card.openAsks: engine and agent requests, sign-in included) plus an unconfirmed message to resend (O-2, always
// the person's). A card with needsYou but no openAsks (older host) counts one.
// O-1 (a child's ask goes to its parent first while that parent's wake is live and it may answer, and is not counted
// then) needs per-item routing from the host (structure/71 gap I-9); today the host routes every child ask to the
// person at once, so every open ask counts. Known gap until the card carries a resend count (asked of lane C): a
// resend is seen only while it is the card's latest open request.
import type { ThreadCard } from "../host/wire.ts";

export function needsYouCount(cards: Iterable<ThreadCard>): number {
  let n = 0;
  for (const c of cards) {
    const resend = c.needsYou?.kind === "resend" ? 1 : 0;
    const asks = c.openAsks ?? (c.needsYou && c.needsYou.kind !== "resend" ? 1 : 0);
    n += asks + resend;
  }
  return n;
}
