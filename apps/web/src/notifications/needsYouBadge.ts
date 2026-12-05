// P5-N: the dock badge's number, kept from HostClient.watchCards (also while the window is hidden, S19): what waits on
// the person across all cards (requests/needsYouCount.ts, the bell's rule), counted again for the changed cards only
// (owner 2026-11-30: a thread streaming next to 10,000 cards costs no pass over them), in full after anything else moved.
// Published only while the cards are live and caught up, so a full sync never shows a partial count (review P2 on
// 27559a0).
import type { CardChanges } from "../host/client.ts";
import type { ThreadCard } from "../host/wire.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";
import { cardsSettled } from "../host/store.ts";

export interface BadgeSource {
  getSnapshot(): { readonly connection: string; readonly state: { readonly cards: Readonly<Record<string, ThreadCard>>; readonly cardsCaughtUp: boolean; readonly machinesReplaying?: readonly string[] } };
  watchCards(listener: (changes: CardChanges) => void): () => void;
}

export function watchNeedsYouCount(source: BadgeSource, publish: (count: number) => void): () => void {
  const counts = new Map<string, number>();
  let total = 0;
  let whole = true; // the next count is a full one (start, after a reset or a stretch not caught up)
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
      total = 0;
      for (const [key, card] of Object.entries(state.cards)) {
        const n = cardNeedsYouCount(card);
        if (n > 0) counts.set(key, n);
        total += n;
      }
    } else {
      for (const id of changes.ids) {
        const card = state.cards[id];
        const n = card ? cardNeedsYouCount(card) : 0;
        total += n - (counts.get(id) ?? 0);
        if (n > 0) counts.set(id, n);
        else counts.delete(id);
      }
    }
    publish(total);
  };
  return source.watchCards(update);
}
