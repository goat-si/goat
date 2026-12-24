import { visibleTimeout } from "../lib/visibleInterval.ts";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import { useEffect, useState, useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { useHostStatusFlag } from "../host/hostStatusFlag.ts";
import { isTurnSummaryReverted, useCheckpointRollbackStore } from "../state/checkpointRollback.ts";
import type { DiffList, TurnCheckpoint } from "../host/wire.ts";
import type { TurnDiffSummary } from "../types.ts";
import { useTimelineIsGitRepo } from "./threadContext.ts";
import { backgroundDiff } from "./backgroundDiff.ts";

/** A turn-specific list is authoritative; never use the host's fallback for another run. */
export function turnDiffFromHost(summary: TurnDiffSummary, list: DiffList): TurnDiffSummary {
  if (list.state !== "ready" || list.scope !== "turn" || list.runId !== summary.runId) return summary;
  const previous = new Map(summary.files.map((file) => [file.path, file]));
  const files = list.files.map((file) => {
    const old = previous.get(file.path);
    const binary = file.binary === true || (file.binary === undefined && old?.binary === true);
    const unknownZero = file.binary === undefined && file.additions === 0 && file.deletions === 0 &&
      file.changeType !== "rename-pure" && (old?.additions === undefined || old.deletions === undefined);
    return binary
      ? { path: file.path, kind: file.changeType ?? "modified", binary: true, additions: undefined, deletions: undefined }
      : { path: file.path, kind: file.changeType ?? "modified", additions: unknownZero ? undefined : file.additions, deletions: unknownZero ? undefined : file.deletions };
  });
  const complete = files.every((file) => !file.binary && file.additions !== undefined && file.deletions !== undefined);
  return { ...summary, files, filesTotal: { count: list.totals.count, additions: complete ? list.totals.additions : undefined, deletions: complete ? list.totals.deletions : undefined } };
}

type CacheEntry = { list: DiffList } | { promise: Promise<DiffList> };

/**
 * backlog P1.md:318: a host with checkpointRevertMarkers marks the turns a checkpoint file restore
 * undid in every vcs_diff list (TurnCheckpoint.reverted, kept in the host's reverts.json). The thread's
 * own turn list (useThreadCheckpoints, read again after a run, a rollback, a reconnect and when the
 * window comes back) decides, so another client or a reload sees the same turns. undefined for an
 * older host or before that list loaded: the browser's own record decides, as before.
 */
export function hostRevertedMark(
  turns: ReadonlyArray<TurnCheckpoint> | undefined,
  runId: string,
  hostMarks: boolean | null,
): boolean | undefined {
  if (hostMarks !== true || !turns) return undefined;
  return turns.some((turn) => turn.runId === runId && turn.reverted === true);
}
const cache = new WeakMap<HostClient, Map<string, CacheEntry>>();
const CACHE_LIMIT = 256;
const trackedClients = new WeakSet<HostClient>();

const NO_SUBSCRIBE = () => () => {};

function clientCache(client: HostClient): Map<string, CacheEntry> {
  let entries = cache.get(client);
  if (!entries) { entries = new Map(); cache.set(client, entries); }
  return entries;
}

// The client outlives virtualized cards, so reconnects must invalidate non-ready entries even
// when no card is mounted. The listener is owned by the client for its lifetime.
function trackReconnect(client: HostClient): void {
  if (trackedClients.has(client)) return;
  trackedClients.add(client);
  let connection = client.getSnapshot().connection;
  client.subscribe(() => {
    const next = client.getSnapshot().connection;
    if (next === "open" && connection !== "open") {
      for (const [key, entry] of clientCache(client)) {
        if (!("list" in entry && entry.list.state === "ready")) clientCache(client).delete(key);
      }
    }
    connection = next;
  });
}

function readDiff(client: HostClient, key: string, threadId: string, runId: string): Promise<DiffList> {
  const entries = clientCache(client);
  const existing = entries.get(key);
  if (existing) return "list" in existing ? Promise.resolve(existing.list) : existing.promise;
  // Queued like every timeline checkpoint read; the shared cache entry is never cancelled by one card.
  const promise = backgroundDiff(client, { threadId, scope: "turn", runId, ignoreWhitespace: false }, new AbortController().signal);
  const entry: CacheEntry = { promise };
  entries.set(key, entry);
  while (entries.size > CACHE_LIMIT) {
    const oldest = entries.keys().next().value;
    if (oldest === undefined) break;
    entries.delete(oldest);
  }
  void promise.then((list) => {
    if (entries.get(key) !== entry) return;
    if (list.state === "ready" && list.scope === "turn" && list.runId === runId) {
      entries.set(key, { list });
    } else entries.delete(key);
  }, () => { if (entries.get(key) === entry) entries.delete(key); });
  return promise;
}

export function useTurnDiffFromHost(turnSummary: TurnDiffSummary, threadId: string | undefined): TurnDiffSummary {
  const client = useOptionalHostClient();
  const isGitRepo = useTimelineIsGitRepo();
  const epoch = useCheckpointRollbackStore((s) => threadId ? (s.diffEpochByThread[threadId] ?? 0) : 0);
  const revertedState = useCheckpointRollbackStore((s) => threadId ? (s.revertedByThread[threadId] ?? null) : null);
  const hostCheckpoints = useCheckpointRollbackStore((s) => threadId ? s.checkpointsByThread[threadId] : undefined);
  const keepsRevertMarks = useHostStatusFlag(client, (c) => c.checkpointRevertMarkers?.());
  const cwd = useSyncExternalStore(
    client ? cardsSubscribeOf(client) : NO_SUBSCRIBE,
    () => {
      const cards = client?.getSnapshot()?.state?.cards;
      return effectiveThreadCwd(threadId && cards ? findThreadCard(cards, threadId) : undefined);
    },
  );
  const key = `${threadId}\0${turnSummary.runId}\0${epoch}\0${cwd ?? ""}`;
  const identity = `${threadId}\0${turnSummary.runId}\0${cwd ?? ""}`;
  const cached = client && threadId ? clientCache(client).get(key) : undefined;
  const [result, setResult] = useState<{ client: HostClient; key: string; identity: string; list: DiffList } | null>(() =>
    client && cached && "list" in cached ? { client, key, identity, list: cached.list } : null,
  );
  const hostDiff = cached && "list" in cached ? cached.list :
    result?.client === client && (result.key === key || (result.identity === identity && result.list.state === "ready")) ? result.list : null;
  // ratchet-allow react-effect-hooks -- read this completed turn's authoritative file list and retry a pending checkpoint
  useEffect(() => {
    if (!client || !threadId || isGitRepo === false) return;
    trackReconnect(client);
    let live = true;
    let pending = false;
    let retryAfterReconnect = false;
    let settled = false;
    let cancelRetry: (() => void) | undefined;
    const read = () => {
      if (!live || pending || settled || client.getSnapshot().connection !== "open") return;
      cancelRetry?.();
      cancelRetry = undefined;
      pending = true;
      void readDiff(client, key, threadId, turnSummary.runId).then((list) => {
        pending = false;
        if (!live) return;
        if (retryAfterReconnect) { retryAfterReconnect = false; read(); return; }
        if (list.state === "waiting_for_checkpoint") cancelRetry = visibleTimeout(read, 2000);
        else { settled = true; setResult({ client, key, identity, list }); }
      }, (error: unknown) => {
        pending = false;
        if (live && retryAfterReconnect) { retryAfterReconnect = false; read(); }
        else if (live) { settled = true; if (!(error instanceof Error && /too many diff reads in flight|\bbusy\b/i.test(error.message))) console.error("Could not load turn diff:", error); }
      });
    };
    read();
    let connection = client.getSnapshot().connection;
    const unsubscribe = client.subscribe(() => {
      const next = client.getSnapshot().connection;
      if (next === "open" && connection !== "open") {
        const entry = clientCache(client).get(key);
        if (entry && "list" in entry && entry.list.state !== "ready") clientCache(client).delete(key);
        settled = false;
        if (pending) retryAfterReconnect = true;
        else read();
      }
      connection = next;
    });
    return () => { live = false; unsubscribe(); cancelRetry?.(); };
  }, [client, threadId, turnSummary.runId, key, identity, isGitRepo]);
  const resolved = hostDiff ? turnDiffFromHost(turnSummary, hostDiff) : turnSummary;
  const hostTurns = hostCheckpoints?.loaded === true && !hostCheckpoints.error ? hostCheckpoints.turns : undefined;
  const hostMark = hostRevertedMark(hostTurns, turnSummary.runId, keepsRevertMarks);
  if (hostMark === false) return resolved.reverted === true ? { ...resolved, reverted: false } : resolved;
  const reverted = hostMark ?? isTurnSummaryReverted(resolved, revertedState);
  return reverted ? (resolved.reverted === true ? resolved : { ...resolved, reverted: true }) : resolved;
}
