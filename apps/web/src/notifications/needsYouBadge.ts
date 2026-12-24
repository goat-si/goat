// P5-N: the dock badge's number, kept from HostClient.watchCards (also while the window is hidden, S19): what waits on
// the person across all cards (requests/needsYouCount.ts, the bell's rule), counted again for the changed cards only
// (owner 2026-11-30: a thread streaming next to 10,000 cards costs no pass over them), in full after anything else moved.
// Published only while the cards are live and caught up, so a full sync never shows a partial count (review P2 on
// 27559a0). Once the host's person inbox has loaded, it decides which asks count (N-0, requests/needsYouCount.ts): a
// child's ask routed to its parent leaves the badge, as the bell and the tray; a new inbox list recounts in full.
// "Only my agents" (P1-15): the badge is an alert, so it counts what the host's push badge counts, the person's own
// threads and bots on this machine (crates/goat2-host-core/src/push/doorbell.rs badge_hint). Two differences: the host
// says 0 until its inbox has settled and skips a thread it could not read, this counts the owned cards in both cases.
// Whose thread it is depends on other cards and on the bots, so it is asked for the few waiting threads at each publish.
import { ownedAlertLineage, type AgentAlertScope, type InboxFeed } from "@goat2/client";
import type { CardChanges } from "../host/client.ts";
import type { BotProfile, ThreadCard } from "../host/wire.ts";
import { cardTotalShare, inboxTally, type InboxTally } from "../requests/needsYouCount.ts";
import { inboxCountReaderFor } from "../requests/inboxCountFeed.ts";
import { cardsSettled } from "../host/store.ts";

export interface BadgeSource {
  getSnapshot(): { readonly connection: string; readonly state: { readonly cards: Readonly<Record<string, ThreadCard>>; readonly bots?: Readonly<Record<string, BotProfile>>; readonly cardsCaughtUp: boolean; readonly machinesReplaying?: readonly string[] } };
  watchCards(listener: (changes: CardChanges) => void): () => void;
}

/** Whose agents the badge counts, and when that choice changes (notificationPrefs). */
export interface BadgeScope {
  readonly get: () => AgentAlertScope;
  readonly subscribe: (listener: () => void) => () => void;
}

const EVERY_AGENT: BadgeScope = { get: () => "all", subscribe: () => () => undefined };

/** The person's own share: the inbox's counted items and the cards counted by themselves, none from another machine. */
function ownedTotal(counts: ReadonlyMap<string, number>, feed: InboxFeed | null, state: ReturnType<BadgeSource["getSnapshot"]>["state"]): number {
  const { cards, bots = {} } = state;
  let total = 0;
  for (const item of feed?.loaded ? feed.items : []) {
    if (item.counted && !item.machine && item.dock && ownedAlertLineage(item.dock.threadId, cards, bots)) total += 1;
  }
  // counts is keyed as the store is, so another machine's card never passes as a local one with the same id.
  for (const [key, n] of counts) if (ownedAlertLineage(key, cards, bots)) total += n;
  return total;
}

export function watchNeedsYouCount(source: BadgeSource, publish: (count: number) => void, scope: BadgeScope = EVERY_AGENT): () => void {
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
    publish(scope.get() === "owned_only" ? ownedTotal(counts, inbox.get(), state) : total);
  };
  const stopInbox = inbox.subscribe(() => {
    tally = inboxTally(inbox.get());
    update({ all: true, ids: new Set() });
  });
  const stopCards = source.watchCards(update);
  // Any other notification setting wakes this too: only a changed choice counts again.
  let shownScope = scope.get();
  const stopScope = scope.subscribe(() => {
    if (scope.get() === shownScope) return;
    shownScope = scope.get();
    update({ all: false, ids: new Set() });
  });
  return () => {
    stopCards();
    stopInbox();
    stopScope();
  };
}
