// The one in-memory draft store for secret request cards. The composer writes a pasted key into it when the
// person chooses to fill an open card, and the card reads it. Nothing here is saved or synced.
import { useSyncExternalStore } from "react";
import {
  createSecretRequestDraftStore,
  type SecretRequestDraft,
} from "@goat2/client/secret-request-drafts";

export const secretRequestDrafts = createSecretRequestDraftStore();

export function secretRequestDraftKey(threadId: string, requestId: string): string {
  return threadId + "\u0000" + requestId;
}

/** A card on screen, as its form's element id. `pending` ends with the answer, and then its draft is deleted. */
export interface SecretCardOnScreen {
  readonly threadId: string;
  readonly requestId: string;
  readonly formId: string;
  readonly pending: boolean;
  /** One plain value can go into it now, so the composer may offer a pasted key. */
  readonly takesPastedKey: boolean;
}

type Subscribe = (listener: () => void) => () => void;
const cardSubscribers = new Map<string, Subscribe>();

/**
 * Keeps the draft while the card is subscribed, which is while it is on screen. The same card always gets the same
 * function, so React subscribes again only when something in it changed.
 */
function cardSubscriber(card: SecretCardOnScreen): Subscribe {
  const { threadId, requestId, formId, pending, takesPastedKey } = card;
  const requestKey = secretRequestDraftKey(threadId, requestId);
  const id = [requestKey, formId, pending, takesPastedKey].join("\u0000");
  const known = cardSubscribers.get(id);
  if (known) return known;
  const subscribe: Subscribe = (listener) => {
    const unsubscribe = secretRequestDrafts.subscribe(listener);
    if (pending) secretRequestDrafts.hold(requestKey);
    else secretRequestDrafts.clear(requestKey);
    const unregister = takesPastedKey ? registerVisibleSecretCard({ threadId, requestKey, formId }) : null;
    return () => {
      // A newer subscription of the same card may own the entry by now.
      if (cardSubscribers.get(id) === subscribe) cardSubscribers.delete(id);
      unregister?.();
      if (pending) secretRequestDrafts.release(requestKey);
      unsubscribe();
    };
  };
  cardSubscribers.set(id, subscribe);
  return subscribe;
}

/** The typed values of a card, kept for two minutes after it leaves the screen. */
export function useSecretRequestDraft(card: SecretCardOnScreen): SecretRequestDraft {
  const read = () => secretRequestDrafts.read(secretRequestDraftKey(card.threadId, card.requestId));
  return useSyncExternalStore(cardSubscriber(card), read, read);
}

export interface VisibleSecretCard {
  readonly threadId: string;
  readonly requestKey: string;
  readonly formId: string;
}

const visibleCards = new Set<VisibleSecretCard>();
const visibleListeners = new Set<() => void>();

/** A card that takes one value is registered while it is on screen. Returns the function that removes it. */
export function registerVisibleSecretCard(card: VisibleSecretCard): () => void {
  visibleCards.add(card);
  for (const listener of visibleListeners) listener();
  return () => {
    visibleCards.delete(card);
    for (const listener of visibleListeners) listener();
  };
}

function subscribeVisible(listener: () => void): () => void {
  visibleListeners.add(listener);
  return () => {
    visibleListeners.delete(listener);
  };
}

function onlyVisibleCard(threadId: string | null): VisibleSecretCard | null {
  if (threadId === null) return null;
  const cards = [...visibleCards].filter((card) => card.threadId === threadId);
  const last = cards.at(-1);
  // One request can be on screen twice (the dock and the timeline). Two requests leave the choice to the person.
  return last && cards.every((card) => card.requestKey === last.requestKey) ? last : null;
}

/** The one card on screen for this thread that a pasted key could fill. With several, the person decides. */
export function useVisibleSecretCard(threadId: string | null): VisibleSecretCard | null {
  return useSyncExternalStore(
    subscribeVisible,
    () => onlyVisibleCard(threadId),
    () => null,
  );
}

/** Puts a pasted key into the card's field and moves focus there. It never submits. */
export function fillVisibleSecretCard(card: VisibleSecretCard, value: string): void {
  if (!visibleCards.has(card)) return;
  secretRequestDrafts.write(card.requestKey, { ...secretRequestDrafts.read(card.requestKey), secret: value });
  document.getElementById(card.formId)?.querySelector<HTMLInputElement>("input")?.focus();
}
