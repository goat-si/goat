import type {
  OrchestrationV2ProjectedTurnItem,
  OrchestrationV2TurnItem,
  RunAttemptId,
} from "@goat2/contracts";

import type { RawThreadFeedEntry } from "./threadActivityTypes";

interface CachedProjectedEntries {
  readonly attemptId: RunAttemptId | null;
  readonly visibility: OrchestrationV2ProjectedTurnItem["visibility"];
  readonly sourceThreadId: OrchestrationV2ProjectedTurnItem["sourceThreadId"];
  readonly sourceItemId: OrchestrationV2ProjectedTurnItem["sourceItemId"];
  readonly entries: ReadonlyArray<RawThreadFeedEntry>;
}

// Keyed on the immutable turn item so retained rows hit cache even when load-earlier
// prepends clone outer projected wrappers with shifted `position` indices.
const projectedEntriesCache = new WeakMap<OrchestrationV2TurnItem, CachedProjectedEntries>();

export function getCachedProjectedEntries(
  row: OrchestrationV2ProjectedTurnItem,
  attemptId: RunAttemptId | null,
): ReadonlyArray<RawThreadFeedEntry> | undefined {
  const cached = projectedEntriesCache.get(row.item);
  if (
    cached &&
    cached.attemptId === attemptId &&
    cached.visibility === row.visibility &&
    cached.sourceThreadId === row.sourceThreadId &&
    cached.sourceItemId === row.sourceItemId
  ) {
    return cached.entries;
  }
  return undefined;
}

export function setCachedProjectedEntries(
  row: OrchestrationV2ProjectedTurnItem,
  attemptId: RunAttemptId | null,
  entries: ReadonlyArray<RawThreadFeedEntry>,
): void {
  projectedEntriesCache.set(row.item, {
    attemptId,
    visibility: row.visibility,
    sourceThreadId: row.sourceThreadId,
    sourceItemId: row.sourceItemId,
    entries,
  });
}
