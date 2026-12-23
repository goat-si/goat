import { useEffect, useRef, useState } from "react";
import { useHostContext } from "../../host/HostProvider.tsx";
import { useStableCallback } from "../../lib/useLatest.ts";
import {
  type MemoryDreamPendingApproval,
  type MemoryStatusSnapshot,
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

/**
 * Which staged proposals a status frame announces (run id and file of each), plus the last finished
 * run, for hosts that do not announce proposals. Status frames arrive several times a second while
 * Dreaming runs; the proposal only needs reloading when this changes.
 */
export function pendingApprovalsKey(status: MemoryStatusSnapshot | null): string {
  const approvals = status?.pendingL1Approvals ?? (status?.pendingL1Approval ? [status.pendingL1Approval] : []);
  const staged = approvals.map((approval) => `${approval.path ?? "MEMORY.md"}@${approval.runId}`).join("|");
  return status?.dreamLastRunAt ? `${staged}#${status.dreamLastRunAt}` : staged;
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
  // Proposals the last status frame announced; null until the next ready frame must reload.
  const loadedKey = useRef<string | null>(null);

  // One identity for the hook's lifetime: the memory status subscription below resubscribes on client and transport
  // only (its deps), and every call reads the latest of both.
  const reload = useStableCallback(async () => {
    const seq = ++requestSeq.current;
    const outcome = await memoryDreamPending(client, transport);
    if (requestSeq.current !== seq) return;
    if (!outcome.ok) {
      // Retry on the next status frame instead of waiting for the proposals to change.
      loadedKey.current = null;
      setProposal(null);
      setError(outcome.message);
    } else {
      setProposal(outcome.value);
      setError(null);
    }
    setLoading(false);
  });

  // oxlint-disable-next-line goat/react-effect-budget -- Refresh the staged proposal from host commands when live memory status announces a different set of proposals.
  useEffect(() => {
    loadedKey.current = null;
    return client.watchMemoryStatus((feed) => {
      if (feed.state !== "ready") {
        loadedKey.current = null;
        return;
      }
      const key = pendingApprovalsKey(feed.status);
      if (key === loadedKey.current) return;
      loadedKey.current = key;
      void reload();
    });
  }, [client, transport, reload]);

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
