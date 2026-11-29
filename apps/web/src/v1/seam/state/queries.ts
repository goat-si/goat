// Seam (lane F): replaces v1 apps/web/src/state/queries.ts @916b5cc. v1 queries.ts holds the environment query atoms. Lifted code imports
// this type (copied verbatim) and, since P3-R 2b, useTurnItemDetail for v1's expanded inspector, read through GOAT 2's get_turn_item.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, OrchestrationV2GetTurnItemResult, ThreadId, TurnItemId } from "@goat/contracts";
import { useEnvironmentQuery } from "../../state/query";
import { turnItemDetailFamily, turnItemDetailKey } from "../goat2/timeline/hostItems";
import type { AsyncResult, Atom } from "effect/reactivity";

/** Reads one item's detail from somewhere other than the environment, as the guest page does. */
export type TurnItemDetailSource = (input: {
  readonly threadId: ThreadId;
  readonly itemId: TurnItemId;
  readonly revision: string;
}) => Atom.Atom<AsyncResult.AsyncResult<OrchestrationV2GetTurnItemResult, unknown>>;

/** v1 useTurnItemDetail (state/queries.ts:487-507): a source (guest pages) wins; otherwise GOAT 2's get_turn_item (P3-R 2b). */
export function useTurnItemDetail(
  target: {
    readonly environmentId: EnvironmentId;
    readonly threadId: ThreadId;
    readonly itemId: TurnItemId;
    readonly revision: string;
  } | null,
  source?: TurnItemDetailSource,
) {
  return useEnvironmentQuery<OrchestrationV2GetTurnItemResult, unknown>(
    target === null
      ? null
      : source
        ? source({ threadId: target.threadId, itemId: target.itemId, revision: target.revision })
        : turnItemDetailFamily(turnItemDetailKey(target.threadId, target.itemId, target.revision)),
  );
}
