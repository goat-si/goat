// The memory browser's wording and limits, free of the memory contract. Building scopes, forget and move requests
// and submitting moves stay in packages/client-runtime/src/memoryBrowsing.ts.

export const MEMORY_FORGET_SELECTION_LIMIT = 40;

/** A memory page as the browser reads it; generic so a full contract page literal is accepted as it is. */
export function presentMemoryPage<
  Page extends {
    readonly items: ReadonlyArray<unknown>;
    readonly nextCursor: string | null;
    readonly indexCoverage?: { readonly status: string } | undefined;
  },
>(page: Page, searching: boolean) {
  if (searching && page.indexCoverage && page.indexCoverage.status !== "available") {
    return "Results are incomplete; memories may still be available";
  }
  if (page.items.length > 0) return null;
  if (page.nextCursor) return "No matching memories on this page. Continue to the next page.";
  return searching ? "No memories found" : "No memories yet.";
}

export function memoryPreview(text: string) {
  const parts: string[] = [];
  let length = 0;
  for (const character of text) {
    if (length++ === 120) break;
    parts.push(character);
  }
  return parts.join("");
}

export function memoryHiddenSelectionLabel(memoryId: string) {
  return `Memory ${memoryId.slice(-8)} · Text hidden`;
}

export function memoryScopeLabel(scope: { readonly kind: "user" | "project" | "thread" }) {
  return scope.kind === "user" ? "User" : scope.kind === "project" ? "Project" : "Thread";
}

/** A move attempt's result; v1's outcomes carry more fields (the retry operation id). */
export type MemoryMoveOutcomeView =
  | { readonly status: "moved" }
  | { readonly status: "uncertain"; readonly receiptCheck?: "missing" | "unsupported" }
  | { readonly status: "stale" }
  | { readonly status: "refused"; readonly code: string | undefined };

export function memoryMoveOutcomeMessage(outcome: MemoryMoveOutcomeView): string {
  switch (outcome.status) {
    case "moved":
      return "Moved.";
    case "uncertain":
      if (outcome.receiptCheck === "missing")
        return "No move receipt was found. Show the memory again to retry.";
      if (outcome.receiptCheck === "unsupported")
        return "Move receipt recovery is unavailable on this environment. Show the memory again to retry.";
      return "Could not confirm the move. Retry uses the same request.";
    case "stale":
      return "The memory changed. Refresh or select it again before moving it.";
    case "refused":
      switch (outcome.code) {
        case "capacity_exceeded":
          return "The destination is full.";
        case "not_found":
        case "source_invalidated":
          return "The destination is no longer available.";
        case "hub_upgrade_required":
          return "Update the memory hub and its members before moving memories.";
        case "forget_pending":
        case "forgotten":
          return "The memory was forgotten or is waiting to be forgotten.";
        default:
          return "The memory could not be moved.";
      }
  }
}
