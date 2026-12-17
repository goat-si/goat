import type { DecisionItem } from "@goat2/client-runtime/state/decision-inbox";
import { rosterSessionKey as sessionKey } from "./BotsTabScreen.rosterStatus";

/**
 * How many open asks each bot owns that wait on the person, keyed by its conversation: asked in
 * that conversation, or by work it launched (the server names the launching conversation as
 * `routing.parentRef`). An ask routed to its parent agent first does not need the person yet.
 * Asks from a person's own threads belong to no bot; they stay in Inbox.
 */
export function countBotOwnedAsks(
  items: ReadonlyArray<Pick<DecisionItem, "ref" | "routing">>,
  sessionKeys: ReadonlySet<string>,
): ReadonlyMap<string, number> {
  const counts = new Map<string, number>();
  for (const item of items) {
    if (item.routing.routedTo !== "person") continue;
    const own = sessionKey(item.ref);
    const parent = item.routing.parentRef ? sessionKey(item.routing.parentRef) : null;
    const owner = sessionKeys.has(own)
      ? own
      : parent !== null && sessionKeys.has(parent)
        ? parent
        : null;
    if (owner !== null) counts.set(owner, (counts.get(owner) ?? 0) + 1);
  }
  return counts;
}
