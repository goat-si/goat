// The one in-memory draft store for secret request cards. The composer writes a pasted key into it when the
// person chooses to fill an open card, and the card reads it. Nothing here is saved or synced.
import { useSyncExternalStore } from "react";
import {
  createSecretRequestDraftStore,
  type SecretRequestDraft,
} from "@goat2/client-runtime/secret-request-drafts";

export const secretRequestDrafts = createSecretRequestDraftStore();

export function secretRequestDraftKey(threadId: string, requestId: string): string {
  return threadId + "\u0000" + requestId;
}

export function useSecretRequestDraft(requestKey: string): SecretRequestDraft {
  return useSyncExternalStore(
    secretRequestDrafts.subscribe,
    () => secretRequestDrafts.read(requestKey),
    () => secretRequestDrafts.read(requestKey),
  );
}

export interface VisibleSecretCard {
  readonly threadId: string;
  readonly requestKey: string;
  /** Moves focus to the card's input, so the person sees what was filled and submits it themselves. */
  readonly focus: () => void;
}

const visibleCards = new Set<VisibleSecretCard>();
const visibleListeners = new Set<() => void>();

/** A card that takes one value calls this while it is on screen. Returns the function that removes it. */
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

/** Puts a pasted key into the card's field. It never submits. */
export function fillVisibleSecretCard(card: VisibleSecretCard, value: string): void {
  if (!visibleCards.has(card)) return;
  secretRequestDrafts.write(card.requestKey, { ...secretRequestDrafts.read(card.requestKey), secret: value });
  card.focus();
}
