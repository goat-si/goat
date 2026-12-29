import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import { cardNeedsYouCount } from "../requests/needsYouCount.ts";

type Cards = Readonly<Record<string, ThreadCard>>;

const NO_CARDS: Cards = {};
const selected = new WeakMap<object, Cards>();

/** Cache waiting cards and their launcher chains per card map so
 * streamed text and unrelated card changes spare InboxBridge. */
export function selectInboxCards(allCards: Cards): Cards {
  const known = selected.get(allCards);
  if (known) return known;
  let out: Record<string, ThreadCard> | null = null;
  for (const card of Object.values(allCards)) {
    if (cardNeedsYouCount(card) === 0) continue;
    for (let at: ThreadCard | undefined = card; at; at = at.parent ? allCards[threadKey(at.parent.threadId, at.machine)] : undefined) {
      if (out === null) out = {};
      const key = threadKey(at.id, at.machine);
      if (out[key] !== undefined) break;
      out[key] = at;
    }
  }
  const cards = out ?? NO_CARDS;
  selected.set(allCards, cards);
  return cards;
}
