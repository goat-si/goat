import { useState } from "react";
import { webT } from "../i18n/index.ts";
import type { OutboxTarget } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { LogLine } from "../host/wire.ts";
import { useClient, useHostSelector, useThreadView } from "../host/HostProvider.tsx";
import type { ServerProviderEntry } from "../providers/wire.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { providerSupportsManualCompaction } from "./contextWindowCatalog.ts";

export const MANUAL_COMPACTION_START_TIMEOUT_MS = 15_000;

export interface ManualCompactionRun {
  readonly inputId: string | null;
  readonly runId: string | null;
  readonly finished: Extract<LogLine, { type: "run.finished" }> | null;
  readonly failure: string | null;
}

/** Correlate an outbox request through the host's distinct input ID before matching a run. */
export function resolveManualCompactionRun(
  lines: ReadonlyArray<LogLine>,
  clientRequestId: string,
): ManualCompactionRun {
  const accepted = lines.findLast(
    (line) => line.type === "input.accepted" && line.clientRequestId === clientRequestId,
  );
  if (!accepted || accepted.type !== "input.accepted") {
    return { inputId: null, runId: null, finished: null, failure: null };
  }
  const started = lines.find(
    (line) =>
      line.type === "run.started" &&
      line.seq > accepted.seq &&
      line.inputIds.includes(accepted.inputId),
  );
  const cancelled = lines.some(
    (line) => line.type === "input.changed" && line.inputId === accepted.inputId && line.cancelled === true,
  );
  const refused = lines.some(
    (line) =>
      line.type === "input.delivered" &&
      line.inputId === accepted.inputId &&
      (line.outcome === "refused" || line.outcome === "dropped"),
  );
  const failure = cancelled
    ? webT("context.cancelled")
    : refused
      ? webT("context.refused")
      : null;
  if (!started || started.type !== "run.started") {
    return { inputId: accepted.inputId, runId: null, finished: null, failure };
  }
  const finished = lines.find(
    (line) =>
      line.type === "run.finished" && line.seq > started.seq && line.runId === started.runId,
  );
  return {
    inputId: accepted.inputId,
    runId: started.runId,
    finished: finished?.type === "run.finished" ? finished : null,
    failure,
  };
}

interface PendingCompaction {
  readonly threadId: string;
  readonly clientRequestId: string;
}

export function useManualCompaction(input: {
  readonly threadId: string | null;
  /** The thread's machine when it runs on another one: /compact is a send, routed like any send to that machine. */
  readonly target?: OutboxTarget;
  readonly canSend?: () => boolean;
  readonly machine?: MachineRef | null | undefined;
  readonly provider: ServerProviderEntry | null | undefined;
  readonly disabledReason: string | null;
}) {
  const { threadId, machine, provider, disabledReason } = input;
  const client = useClient();
  const view = useThreadView(threadId ? threadKey(threadId, machine) : null);
  const [pendingByThread, setPendingByThread] = useState<Record<string, PendingCompaction>>({});
  const [error, setError] = useState<{ readonly threadId: string; readonly message: string } | null>(null);
  const [timedOutIds, setTimedOutIds] = useState<ReadonlySet<string>>(() => new Set());
  const pending = threadId ? pendingByThread[threadId] ?? null : null;
  const requestId = pending?.clientRequestId ?? null;
  const outboxEntry = useHostSelector((state) =>
    requestId
      ? state.outbox.find((entry) => entry.clientRequestId === requestId) ?? null
      : null,
  );
  const run = requestId
    ? resolveManualCompactionRun(view?.lines ?? [], requestId)
    : null;

  const outboxFailed = outboxEntry?.status === "failed";
  const timedOut = requestId !== null && timedOutIds.has(requestId) && view?.caughtUp === true && !run?.inputId;
  if (pending && requestId && (run?.finished || run?.failure || outboxFailed || timedOut)) {
    setError(run?.finished
      ? (run.finished.outcome === "completed" ? null : { threadId: pending.threadId, message: run.finished.reason ?? webT("context.outcome", { outcome: run.finished.outcome }) })
      : { threadId: pending.threadId, message: run?.failure ?? (outboxFailed ? outboxEntry?.error ?? webT("context.hostRejected") : webT("context.timeout")) });
    setPendingByThread((current) => {
      const next = { ...current };
      delete next[pending.threadId];
      return next;
    });
  }

  const supported = providerSupportsManualCompaction(provider);
  const compacting = pending !== null;
  const onCompact = () => {
    if (!supported || !threadId || disabledReason || pending || input.canSend?.() === false) return;
    setError(null);
    const entry = client.sendMessage(input.target ?? { threadId, ...(machine ? { machine } : {}) }, "/compact", "followup");
    setPendingByThread((current) => ({ ...current, [threadId]: { threadId, clientRequestId: entry.clientRequestId } }));
    window.setTimeout(() => {
      setTimedOutIds((current) => new Set(current).add(entry.clientRequestId));
    }, MANUAL_COMPACTION_START_TIMEOUT_MS);
  };

  return {
    onCompact: supported ? onCompact : undefined,
    compacting,
    compactDisabled: compacting || disabledReason !== null,
    compactDisabledReason: compacting ? webT("context.compacting") : disabledReason,
    compactError: error?.threadId === threadId ? error.message : null,
  };
}
