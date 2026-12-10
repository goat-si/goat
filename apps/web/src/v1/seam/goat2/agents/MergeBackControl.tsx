import { useState, useSyncExternalStore } from "react";
import type { ThreadCard } from "@goat2/contracts-rs";
import { ThreadDetailsControl } from "../../../components/chat/ThreadDetailsControl";
import { newId, type HostClient } from "../../../../host/client.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { useWebT } from "../../../../i18n/index.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider";

const NO_SUBSCRIBE = () => () => {};
const EMPTY_LINES: LogLine[] = [];
type MergeRequest = { requestId: string; target: string; runId?: string };
// Merge requests whose outcome is unknown, kept per client so a retry reuses the request id (they outlive the row).
const uncertainMerges = new WeakMap<HostClient, Map<string, MergeRequest>>();
const mergeListeners = new Set<() => void>();
const subscribeUncertainMerges = (listener: () => void) => {
  mergeListeners.add(listener);
  return () => { mergeListeners.delete(listener); };
};
const notifyUncertainMerges = () => { for (const listener of mergeListeners) listener(); };

// React Compiler cannot compile a component holding try/finally, so the merge request runs in this module function.
async function requestMergeBack(
  client: HostClient,
  { threadId, target, requestScope, canMerge, runId, onOpen, setBusy, setError, t }: {
    threadId: string; target: string; requestScope: string; canMerge: boolean | undefined; runId: string | undefined;
    onOpen: (id: string) => void; setBusy: (busy: boolean) => void; setError: (error: string | null) => void;
    t: ReturnType<typeof useWebT>;
  },
): Promise<void> {
  const requests = uncertainMerges.get(client) ?? new Map<string, MergeRequest>();
  const prior = requests.get(requestScope);
  const request = prior ?? (canMerge ? { requestId: newId(), target, ...(runId ? { runId } : {}) } : null);
  if (!request) return;
  requests.set(requestScope, request);
  uncertainMerges.set(client, requests);
  notifyUncertainMerges();
  setBusy(true);
  setError(null);
  try {
    const result = await client.command({
      type: "merge_back", threadId, targetThreadId: request.target,
      ...(request.runId ? { runId: request.runId } : {}),
    }, request.requestId);
    if (result.ok) {
      requests.delete(requestScope);
      notifyUncertainMerges();
      onOpen(request.target);
    } else {
      const uncertain = result.error?.code === "unknown_outcome" || result.error?.reason === "unknown_outcome";
      if (!uncertain && !(prior && result.error?.reason === "not_connected")) {
        requests.delete(requestScope);
        notifyUncertainMerges();
      }
      setError(result.error?.message ?? t("lineage.mergeFailed"));
    }
  } catch {
    setError(t("lineage.mergeFailed"));
  } finally {
    setBusy(false);
  }
}

export function MergeBackControl({ threadId, card, onOpen }: {
  threadId: string;
  card: ThreadCard;
  onOpen: (id: string) => void;
}) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const view = useSyncExternalStore(
    client?.subscribe ?? NO_SUBSCRIBE,
    () => client?.getSnapshot().state.threads[threadId] ?? null,
    () => null,
  );
  const lines = view?.lines ?? EMPTY_LINES;
  const latestRunEvent = lines.findLast(line =>
    line.type === "run.accepted" || line.type === "run.started" || line.type === "run.finished");
  const runId = latestRunEvent?.type === "run.finished" && latestRunEvent.outcome === "completed"
    ? latestRunEvent.runId : undefined;
  // With an older run outside the loaded page the owner resolves the latest stable
  // point under its durable admission. Never fall back past a newer unfinished run.
  const canMerge = !card.activeRunId && (runId !== undefined ||
    (!latestRunEvent && view?.caughtUp === true && view.childHasOlder));
  const target = card.forkedFrom ? threadKey(card.forkedFrom.threadId, card.machine) : null;
  const requestScope = JSON.stringify([threadId, card.epoch, target, card.forkedFrom?.epoch]);
  const pending = useSyncExternalStore(
    subscribeUncertainMerges,
    () => (client ? uncertainMerges.get(client)?.get(requestScope) : undefined),
    () => undefined,
  );

  if (!target) return null;
  const merge = async () => {
    if (!client || busy) return;
    await requestMergeBack(client, { threadId, target, requestScope, canMerge, runId, onOpen, setBusy, setError, t });
  };
  return <div>
    <ThreadDetailsControl size="sm" variant="ghost" part="row" disabled={busy || !client || (!canMerge && !pending)} onClick={() => void merge()}>
      {t("lineage.mergeBack")}
    </ThreadDetailsControl>
    {error && <p role="alert">{error}</p>}
  </div>;
}
