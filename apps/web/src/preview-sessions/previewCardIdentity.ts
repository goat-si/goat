import type { PreviewCard } from "./PreviewSessionStack.tsx";

/** One id per tab, whichever of a screen call, a cursor or the live session reports it. Pins, expansion and closing are kept by it. */
export function browserTabCardId(threadId: string, tabId: string): string {
  return JSON.stringify([threadId, "tab", tabId]);
}

/** Puts a card at the Map slot of the card it replaces, so an upgrade never changes the order, and remembers that card's id. */
export function setCardPreservingOrder(
  map: Map<string, PreviewCard>,
  replacedKey: string | undefined,
  nextKey: string,
  value: PreviewCard,
): void {
  const replaces = replacedKey !== undefined && replacedKey !== nextKey ? replacedKey : undefined;
  const priorId = replaces ?? map.get(nextKey)?.priorId;
  const next = priorId === undefined ? value : { ...value, priorId };
  if (replaces !== undefined && map.has(replaces) && !map.has(nextKey)) {
    const entries = [...map.entries()];
    map.clear();
    for (const [key, card] of entries) {
      if (key === replaces) map.set(nextKey, next);
      else map.set(key, card);
    }
    return;
  }
  if (replaces !== undefined) map.delete(replaces);
  map.set(nextKey, next);
}

/** The card once its tab is known. */
export function withTabIdentity(card: PreviewCard, live: Partial<PreviewCard> & Pick<PreviewCard, "id">): PreviewCard {
  return { ...card, ...live, ...(card.id === live.id ? {} : { priorId: card.id }) };
}

/** Whether a live card is the one a pin was made on, also when the pin is older than the card's id. */
export function isCardOf(card: PreviewCard, pinnedId: string): boolean {
  return card.id === pinnedId || card.priorId === pinnedId;
}
