// Attention for one board (Cycle 06): what needs the person (emergency, blocked, urgent, unanswered asks, one per
// conversation) and the hold note. The store derives the items once per change (boardState.ts deriveAttention, with
// holdThreadPriorityRank holding resolved items in place while the board is open); this hook only selects them.
import type { BoardStore, ShownAttention } from "./boardState.ts";
import { useBoardSelector } from "./useBoard.ts";

export interface BoardAttention {
  readonly items: readonly ShownAttention[];
  /** Unresolved conversations the person can still act on (the entry badge); stale ones are not counted. */
  readonly count: number;
  readonly held: boolean;
}

export function useBoardAttention(store: BoardStore): BoardAttention {
  const items = useBoardSelector(store, (snapshot) => snapshot.shownAttention);
  const count = useBoardSelector(store, (snapshot) => snapshot.attentionCount);
  const held = useBoardSelector(store, (snapshot) => snapshot.held);
  return { items, count, held };
}

/** The entry badge alone: re-renders only when the count changes. */
export function useBoardAttentionCount(store: BoardStore): number {
  return useBoardSelector(store, (snapshot) => snapshot.attentionCount);
}

