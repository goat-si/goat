import type { ChannelListBotThreadsResult } from "@goat2/contracts";
import { useMemo, useState } from "react";
import { useDisplayGeneration } from "../../persistence/pairedDisplayCache";
import { queryDenied } from "../../persistence/queryDenied";
import type { EnvironmentQueryView } from "../../state/query";

/** A refused read can still carry its previous success. Only a new answer unlocks the scope. */
export function useWorkRefused<T>(scope: string, query: EnvironmentQueryView<T>, refused: boolean) {
  const [blocked, setBlocked] = useState<string | null>(null);
  const denied = refused || queryDenied(query.cause);
  const next = denied ? scope : blocked === scope && !query.successResult ? scope : null;
  if (blocked !== next) setBlocked(next);
  return next !== null;
}


/**
 * Where a bot's work list is kept while its computer is offline: per computer and bot, the way the
 * list is read, never per conversation thread. The chat and Home both keep it here, so a thread
 * change just before a drop cannot leave one of them without it.
 */
export const goatBotWorkListScope = (environmentId: string | null, botId: string | null) =>
  JSON.stringify([environmentId, botId]);

/** Removal, re-pairing or account replacement retires the old work even if the id is reused. */
export function useWorkScope(environmentId: string | null, botId: string | null) {
  const generation = useDisplayGeneration(environmentId ?? "");
  const scope = goatBotWorkListScope(environmentId, botId);
  return generation ? JSON.stringify([scope, generation]) : scope;
}

/** The work list the chat keeps for its computer and bot, for Home when it has none of its own. */
export interface GoatBotKeptWork {
  readonly scope: string;
  readonly list: ChannelListBotThreadsResult;
}

/**
 * The last answer read for this scope, kept while its computer is offline or its reconnect read is
 * still in flight so the work it listed stays readable without flashing empty. Nothing is fetched
 * for it; settled failures or disabled reads return null.
 */
export function useKeptWhileOffline<T>(
  data: T | null,
  scope: string,
  offline: boolean,
  pending = false,
): T | null {
  const [kept, setKept] = useState<{ scope: string; signature: string; data: T } | null>(null);
  // Renders that did not change the answer (a streamed reply) do not serialize it again.
  const signature = useMemo(() => (data === null ? null : JSON.stringify(data)), [data]);
  if (
    signature !== null &&
    data !== null &&
    (kept?.scope !== scope || kept.signature !== signature)
  )
    setKept({ scope, signature, data });
  if (kept !== null && data === null && !offline && !pending)
    setKept(null);
  return data ?? ((offline || pending) && kept?.scope === scope ? kept.data : null);
}

/**
 * A work read kept per computer and bot while offline or reconnecting (see goatBotWorkListScope);
 * with no read of its own, the chat's kept list for the same scope, so Home lists whatever the
 * chat left to it.
 */
export function useKeptWork<T>(
  data: T | null,
  scope: string,
  offline: boolean,
  chat?: { readonly scope: string; readonly list: T } | null,
  pending = false,
): T | null {
  const kept = useKeptWhileOffline(data, scope, offline, pending);
  return kept ?? ((offline || pending) && chat?.scope === scope ? chat.list : null);
}

export function useKeptChildren<T>(
  query: EnvironmentQueryView<T>, scope: string, keep: boolean, parentRefused: boolean,
) {
  const refused = useWorkRefused(scope, query, parentRefused);
  return useKeptWhileOffline(refused ? null : query.data, scope, keep && !refused, !refused && query.isPending);
}
