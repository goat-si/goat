/**
 * At most one ambient shimmer moves on a screen at once. The claim with the highest rank wins;
 * ties go to the newest claim. Shared between Web and Mobile timelines.
 */
export interface WorkShimmerArbiter {
  readonly claim: (label: number, rank: number) => void;
  readonly release: (label: number) => void;
  readonly owner: () => number | null;
  readonly subscribe: (listener: () => void) => () => void;
}

export function createWorkShimmerArbiter(): WorkShimmerArbiter {
  const claims = new Map<number, { readonly rank: number; readonly seq: number }>();
  const listeners = new Set<() => void>();
  let seq = 0;
  let owner: number | null = null;

  const settle = () => {
    let next: number | null = null;
    let bestRank = -Infinity;
    let bestSeq = -Infinity;
    for (const [label, entry] of claims) {
      if (entry.rank > bestRank || (entry.rank === bestRank && entry.seq > bestSeq)) {
        next = label;
        bestRank = entry.rank;
        bestSeq = entry.seq;
      }
    }
    if (next === owner) return;
    owner = next;
    for (const listener of listeners) listener();
  };

  return {
    claim: (label, rank) => {
      seq += 1;
      claims.set(label, { rank, seq });
      settle();
    },
    release: (label) => {
      if (claims.delete(label)) settle();
    },
    owner: () => owner,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}
