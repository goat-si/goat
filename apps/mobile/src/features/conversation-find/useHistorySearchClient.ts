import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId } from "@goat/contracts";
import type { Goat2HistorySearchClient } from "@goat/client-runtime/goat2/history-search";
import * as Option from "effect/Option";

import { environmentSession } from "../../state/session";

/**
 * The W4-1 history search of a GOAT 2 (Pen) connection, or null: an older server has no scoped chat
 * history search, so the find bar shows no Search history there.
 */
export function useHistorySearchClient(environmentId: EnvironmentId): Goat2HistorySearchClient | null {
  const session = useAtomValue(environmentSession.preparedConnectionValueAtom(environmentId));
  const rpc = useAtomValue(environmentSession.transportSessionValueAtom(environmentId));
  if (Option.isNone(session) || Option.isNone(rpc)) return null;
  if (session.value.target?._tag !== "Goat2PenConnectionTarget") return null;
  return rpc.value.client as unknown as Goat2HistorySearchClient;
}
