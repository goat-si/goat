import { useCallback, useEffect, useRef, useState } from "react";
import { useHostContext } from "../../host/HostProvider.tsx";
import {
  type MemoryDreamPendingApproval,
} from "../../host/memory.ts";
import { memoryDreamPending, memoryDreamResolve } from "../../host/memoryReview.ts";
import { useWebT } from "../../i18n/index.ts";
import type { RemoteMemoryClient } from "../../host/remoteMemoryClient.ts";

export interface MemoryDreamReviewState {
  readonly proposal: MemoryDreamPendingApproval | null;
  readonly loading: boolean;
  readonly resolving: boolean;
  readonly error: string | null;
  readonly reload: () => Promise<void>;
  readonly resolve: (approve: boolean) => Promise<boolean>;
}

/** `scopedClient`: another machine's memory (Settings > Memory there); this host's own by default. */
export function useMemoryDreamReview(scopedClient?: RemoteMemoryClient | null): MemoryDreamReviewState {
  const webT = useWebT();
  const host = useHostContext();
  const client = scopedClient ?? host.client;
  const transport = host.rawTransport ?? host.transport ?? null;
  const [proposal, setProposal] = useState<MemoryDreamPendingApproval | null>(null);
  const [loading, setLoading] = useState(true);
  const [resolving, setResolving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const requestSeq = useRef(0);

  // Kept by hand: the memory status subscription below depends on it (a new identity would resubscribe).
  const reload = useCallback(async () => {
    const seq = ++requestSeq.current;
    const outcome = await memoryDreamPending(client, transport);
    if (requestSeq.current !== seq) return;
    if (!outcome.ok) {
      setProposal(null);
      setError(outcome.message);
    } else {
      setProposal(outcome.value);
      setError(null);
    }
    setLoading(false);
  }, [client, transport]);

  // oxlint-disable-next-line goat/react-effect-budget -- Refresh the staged proposal from host commands whenever live memory status changes.
  useEffect(() => client.watchMemoryStatus((feed) => {
    if (feed.state === "ready") void reload();
  }), [client, reload]);

  const resolve = async (approve: boolean) => {
    const expectedRunId = proposal?.runId;
    if (!expectedRunId) {
      setError(webT("settings.memory.dreamReview.noLongerPending"));
      await reload();
      return false;
    }
    setResolving(true);
    setError(null);
    const outcome = await memoryDreamResolve(client, { approve, expectedRunId }, transport);
    if (!outcome.ok) {
      setError(outcome.message);
      setResolving(false);
      return false;
    }
    if (!outcome.value) {
      setError(webT("settings.memory.dreamReview.noLongerPending"));
      setResolving(false);
      await reload();
      return false;
    }
    await reload();
    setResolving(false);
    return true;
  };

  return { proposal, loading, resolving, error, reload, resolve };
}
