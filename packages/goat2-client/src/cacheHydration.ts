// The cold-start state a host client rebuilds from its card cache (Part 3 Wave 7, from the web HostClient constructor).
import { collectAcceptedClientRequestIds } from "./outbox.ts";
import type { CacheSnapshot } from "./clientSharedTypes.ts";
import { emptyState, emptyThread, type HostState } from "./hostStore.ts";
import { threadKey } from "./threadIdentity.ts";

export interface HydratedCache {
  readonly state: HostState;
  /** Every client request id the cached lines show accepted (dropped threads too): the outbox forgets those. */
  readonly acceptedIds: ReadonlySet<string>;
  /** The kept cached threads, oldest card time first: they are closed threads until a view shows them. */
  readonly closedThreads: string[];
}

/**
 * A remote card cached under its bare id (a cache written before machine-scoped keys) is re-keyed, so it can never stand
 * in for a local thread with the same id. Each cached transcript becomes a thread view whose cursor is its card's epoch
 * and last line; only the `kept` newest by card time stay.
 */
export function hydrateCachedState(cached: CacheSnapshot | null, kept: number): HydratedCache {
  const state = emptyState();
  const acceptedIds = new Set<string>();
  if (!cached) return { state, acceptedIds, closedThreads: [] };
  state.cards = Object.fromEntries(Object.entries(cached.cards).map(([key, card]) => [card.machine && key === card.id ? threadKey(card.id, card.machine) : key, card]));
  state.bots = cached.bots;
  for (const [threadId, lines] of Object.entries(cached.lines ?? {})) {
    const card = cached.cards[threadId];
    const last = lines.at(-1);
    const replayRule = cached.replayRules?.[threadId];
    const foldedTurns = cached.foldedTurns?.[threadId];
    for (const id of collectAcceptedClientRequestIds(lines)) acceptedIds.add(id);
    state.threads[threadId] = { ...emptyThread(threadId, null), lines, hasOlder: (lines[0]?.seq ?? 1) > 1,
      cursor: card && last ? { epoch: card.epoch, seq: last.seq } : null, ...(replayRule === undefined ? {} : { replayRule }),
      ...(foldedTurns && foldedTurns.length > 0 ? { foldedTurns } : {}) };
  }
  const byAge = Object.keys(state.threads).sort((a, b) => (cached.cards[a]?.updatedAt ?? "").localeCompare(cached.cards[b]?.updatedAt ?? ""));
  for (const id of byAge.slice(0, Math.max(0, byAge.length - kept))) delete state.threads[id];
  return { state, acceptedIds, closedThreads: byAge.slice(-kept) };
}

