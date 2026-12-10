// P5-N: the dock badge's number, kept from HostClient.watchCards (also while the window is hidden, S19): what waits on
// the person across all cards (requests/needsYouCount.ts, the bell's rule), counted again for the changed cards only
// (owner 2026-11-30: a thread streaming next to 10,000 cards costs no pass over them), in full after anything else moved.
// Published only while the cards are live and caught up, so a full sync never shows a partial count (review P2 on
// 27559a0). Once the host's person inbox has loaded, it decides which asks count (N-0, requests/needsYouCount.ts): a
// child's ask routed to its parent leaves the badge, as the bell and the tray; a new inbox list recounts in full.
import type { CardChanges } from "../host/client.ts";
import type { ThreadCard } from "../host/wire.ts";
import { cardTotalShare, inboxTally, type InboxTally } from "../requests/needsYouCount.ts";
import { inboxCountReaderFor } from "../requests/inboxCountFeed.ts";
import { cardsSettled } from "../host/store.ts";

export interface BadgeSource {
  getSnapshot(): { readonly connection: string; readonly state: { readonly cards: Readonly<Record<string, ThreadCard>>; readonly cardsCaughtUp: boolean; readonly machinesReplaying?: readonly string[] } };
  watchCards(listener: (changes: CardChanges) => void): () => void;
}

export function watchNeedsYouCount(source: BadgeSource, publish: (count: number) => void): () => void {
  const counts = new Map<string, number>();
  let total = 0;
  let whole = true; // the next count is a full one (start, after a reset or a stretch not caught up)
  const inbox = inboxCountReaderFor(source);
  let tally: InboxTally | null = inboxTally(inbox.get());
  const update = (changes: CardChanges) => {
    const { connection, state } = source.getSnapshot();
    // Settled (R-D): a machine's cards being sent again after its reset would show as a dip, then a rise.
    if (connection !== "open" || !cardsSettled(state)) {
      whole = true;
      return;
    }
    if (whole || changes.all) {
      whole = false;
      counts.clear();
      total = tally?.counted ?? 0;
      for (const [key, card] of Object.entries(state.cards)) {
        const n = cardTotalShare(card, tally);
        if (n > 0) counts.set(key, n);
        total += n;
      }
    } else {
      for (const id of changes.ids) {
        const card = state.cards[id];
        const n = card ? cardTotalShare(card, tally) : 0;
        total += n - (counts.get(id) ?? 0);
        if (n > 0) counts.set(id, n);
        else counts.delete(id);
      }
    }
    publish(total);
  };
  const stopInbox = inbox.subscribe(() => {
    tally = inboxTally(inbox.get());
    update({ all: true, ids: new Set() });
  });
  const stopCards = source.watchCards(update);
  return () => {
    stopCards();
    stopInbox();
  };
}
