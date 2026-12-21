/**
 * Live `EnvironmentThreadShell` projection and incremental sync into the active Rust SQLite index.
 */

import { decodeRemoteMachineThreadId } from "@goat2/client";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { isSideChatThread } from "@goat2/contracts";

import {
  RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE,
  RUST_PRIORITY_FLAG_NEEDS_YOU,
  RUST_PRIORITY_FLAG_PINNED,
  RUST_PRIORITY_FLAG_PROVIDER_WAIT,
  RUST_PRIORITY_FLAG_REMOTE_DELEGATED,
  RUST_PRIORITY_FLAG_RUNNING,
  RUST_PRIORITY_FLAG_UNREAD,
  RUST_PRIORITY_FLAG_WOKE,
  RUST_SHELL_MAX_CARDS_PER_TX,
  type ActiveRustShellStore,
  type RustShellCardKey,
  type RustShellCardRecord,
} from "../persistence/rustShellStore";
import { rustShellScopedMachineId } from "../persistence/shell-cold-index";
import {
  canonicalThreadLookupKey,
  parseRustShellScopedMachineId,
} from "./rustShellQuerySummary";

function parseIsoMs(iso: string | null | undefined): number {
  if (typeof iso !== "string" || iso.length === 0) return 0;
  const parsed = Date.parse(iso);
  return Number.isNaN(parsed) ? 0 : parsed;
}

const ACTIVE_RUNTIME_STATUSES: ReadonlySet<string> = new Set([
  "preparing",
  "queued",
  "starting",
  "running",
  "waiting",
]);

const QUEUED_TURN_START_GRACE_MS = 2 * 60 * 1_000;

function hasShellUnseenCompletion(shell: EnvironmentThreadShell): boolean {
  const automatic =
    shell.notificationCompletedAt === undefined
      ? shell.latestRun?.status === "interrupted" || shell.latestRun?.status === "cancelled"
        ? null
        : shell.latestRun?.completedAt
      : shell.notificationCompletedAt;
  const times = [automatic, shell.markedUnreadCompletionAt]
    .map((at) => Date.parse(at ?? ""))
    .filter(Number.isFinite);
  if (times.length === 0 || !shell.lastVisitedAt) return false;
  const visited = Date.parse(shell.lastVisitedAt);
  return Number.isNaN(visited) || Math.max(...times) > visited;
}

function hasShellQueuedTurnStart(shell: EnvironmentThreadShell, nowMs: number): boolean {
  const runtimeStatus = shell.runtime?.status;
  if (runtimeStatus === "preparing" || runtimeStatus === "queued" || runtimeStatus === "starting") {
    return true;
  }
  if (shell.latestUserMessageAt == null) return false;
  const session = (shell as { readonly session?: { readonly status?: string } | null }).session;
  if (session?.status === "error") return false;
  const messageAt = Date.parse(shell.latestUserMessageAt);
  if (Number.isNaN(messageAt)) return false;
  if (Math.abs(nowMs - messageAt) > QUEUED_TURN_START_GRACE_MS) return false;
  const turn = shell.latestRun ?? null;
  if (turn === null) return true;
  return [turn.requestedAt, turn.startedAt, turn.completedAt].every(
    (candidate) => candidate == null || Date.parse(candidate) < messageAt,
  );
}

function resolveShellWokeFlag(shell: EnvironmentThreadShell, nowMs: number): {
  readonly snoozed: boolean;
  readonly woke: boolean;
} {
  const visitedMs = shell.lastVisitedAt != null ? Date.parse(shell.lastVisitedAt) : Number.NaN;
  const isUnvisitedSince = (ts: string | null | undefined): boolean => {
    if (ts == null) return false;
    const ms = Date.parse(ts);
    if (Number.isNaN(ms)) return false;
    return Number.isNaN(visitedMs) || visitedMs < ms;
  };
  const settled = shell.settledOverride === "settled";
  const snoozedUntil = shell.snoozedUntil;
  if (snoozedUntil == null) {
    const wokeAt = (shell as { readonly wokeAt?: string | null }).wokeAt ?? null;
    return {
      snoozed: false,
      woke: !settled && shell.lastVisitedAt !== undefined && isUnvisitedSince(wokeAt),
    };
  }
  const wakeAtMs = Date.parse(snoozedUntil);
  if (Number.isNaN(wakeAtMs)) return { snoozed: false, woke: false };
  const request = shell.source?.pendingRuntimeRequest;
  const snoozedAtMs =
    (shell as { readonly snoozedAt?: string | null }).snoozedAt != null
      ? Date.parse((shell as { readonly snoozedAt?: string | null }).snoozedAt!)
      : Number.NaN;
  const runtime = shell.runtime ?? null;
  const runtimeStatusRaw: string | null = runtime?.status ?? null;
  const failedAt =
    runtimeStatusRaw === "failed" || runtimeStatusRaw === "error"
      ? shell.latestRun?.status === "failed"
        ? (shell.latestRun.completedAt ?? null)
        : (runtime?.updatedAt ?? null)
      : undefined;
  const raisedHand =
    Boolean(shell.hasPendingApprovals) ||
    Boolean(shell.hasPendingUserInput) ||
    (request != null) ||
    shell.pendingSubagentRequest != null ||
    ((shell as { readonly pendingGuestMessageCount?: number }).pendingGuestMessageCount ?? 0) > 0 ||
    (failedAt !== undefined &&
      (Number.isNaN(snoozedAtMs) || (failedAt != null && Date.parse(failedAt) > snoozedAtMs)));
  if (raisedHand) {
    const wakeCandidate =
      failedAt != null && (Number.isNaN(snoozedAtMs) || Date.parse(failedAt) > snoozedAtMs)
        ? failedAt
        : (runtime?.updatedAt ?? (shell as { readonly snoozedAt?: string | null }).snoozedAt ?? null);
    return {
      snoozed: false,
      woke: !settled && shell.lastVisitedAt !== undefined && isUnvisitedSince(wakeCandidate),
    };
  }
  if (wakeAtMs <= nowMs) {
    return {
      snoozed: false,
      woke: !settled && shell.lastVisitedAt !== undefined && isUnvisitedSince(snoozedUntil),
    };
  }
  return { snoozed: true, woke: false };
}

/** Computes the exact `launcherKey` for a shell, matching `launchFoldParentKey(shell)` 100%. */
export function computeShellLauncherKey(shell: EnvironmentThreadShell): string | null {
  const envId = String(shell.environmentId);
  const rel = shell.lineage?.relationshipToParent ?? null;
  const organizedParent = (
    shell as { readonly organizedParentThreadId?: string | null | undefined }
  ).organizedParentThreadId;
  if (organizedParent !== undefined) {
    if (organizedParent === null || shell.pinnedAt != null || rel === "subagent") return null;
    return `${envId}:${organizedParent}`;
  }
  const launchedBy = shell.source?.launchedBy;
  if (launchedBy === undefined) return null;
  const foldsUnder =
    launchedBy.kind === "launch" &&
    (launchedBy.via !== "delegate_task" || launchedBy.environmentId != null) &&
    rel !== "subagent" &&
    shell.pinnedAt == null;
  if (!foldsUnder) return null;
  return `${launchedBy.environmentId ?? envId}:${launchedBy.threadId}`;
}

const projectedRecordCache = new WeakMap<EnvironmentThreadShell, RustShellCardRecord>();

/** Projects a live `EnvironmentThreadShell` into a `RustShellCardRecord` (cached by shell reference when time-independent). */
export function projectLiveShellToRustCard(
  shell: EnvironmentThreadShell,
  nowMs?: number,
): RustShellCardRecord {
  const canUseCache = nowMs === undefined && shell.snoozedUntil == null;
  if (canUseCache) {
    const cached = projectedRecordCache.get(shell);
    if (cached !== undefined) return cached;
  }
  const effectiveNowMs = nowMs ?? Date.now();
  const envId = String(shell.environmentId);
  const remoteId = decodeRemoteMachineThreadId(String(shell.id));
  const nodeId = shell.source?.remoteMachine?.nodeId ?? remoteId?.nodeId ?? envId;
  const rawThreadId = remoteId ? remoteId.threadId : String(shell.id);
  const remoteProject = decodeRemoteMachineThreadId(String(shell.projectId));
  const canonicalProjectId = remoteProject ? remoteProject.threadId : String(shell.projectId);
  const archived = shell.archivedAt !== null;
  const rel = shell.lineage?.relationshipToParent ?? null;
  const launchedBy = shell.source?.launchedBy;
  const isRemoteDelegated =
    launchedBy?.kind === "launch" &&
    launchedBy.via === "delegate_task" &&
    launchedBy.environmentId != null &&
    rel !== "subagent";
  const launcherKey = computeShellLauncherKey(shell);
  const isSubagentHidden = rel === "subagent" && shell.source?.botWorkKind !== "coding";
  const isRoot = launcherKey === null && !isSubagentHidden && !isSideChatThread(shell);
  const runtimeStatus = shell.runtime?.status ?? null;
  const running =
    !archived &&
    (shell.latestRun?.status === "running" ||
      (runtimeStatus !== null && ACTIVE_RUNTIME_STATUSES.has(runtimeStatus)) ||
      (shell.pendingBackgroundTasks?.length ?? 0) > 0);
  const remoteNeedsYou =
    (shell.source as { readonly remoteNeedsYou?: boolean } | undefined)?.remoteNeedsYou === true;
  const needsYou =
    !archived &&
    (shell.hasPendingApprovals ||
      shell.hasPendingUserInput ||
      shell.pendingSubagentRequest != null ||
      remoteNeedsYou);

  let priorityFlags = 0;
  if (!archived) {
    const { snoozed, woke } = resolveShellWokeFlag(shell, effectiveNowMs);
    if (needsYou) priorityFlags |= RUST_PRIORITY_FLAG_NEEDS_YOU;
    if (running) priorityFlags |= RUST_PRIORITY_FLAG_RUNNING;
    if (!snoozed && hasShellUnseenCompletion(shell)) {
      priorityFlags |= RUST_PRIORITY_FLAG_UNREAD;
    }
    if (shell.pinnedAt != null) priorityFlags |= RUST_PRIORITY_FLAG_PINNED;
    if (shell.settledOverride === "active") priorityFlags |= RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE;
    if (
      shell.source?.providerWait != null ||
      runtimeStatus === "idle" ||
      (runtimeStatus as string | null) === "retrying" ||
      hasShellQueuedTurnStart(shell, effectiveNowMs)
    ) {
      priorityFlags |= RUST_PRIORITY_FLAG_PROVIDER_WAIT;
    }
    if (woke) priorityFlags |= RUST_PRIORITY_FLAG_WOKE;
    if (isRemoteDelegated) priorityFlags |= RUST_PRIORITY_FLAG_REMOTE_DELEGATED;
  }

  const updatedAtMs = Math.max(
    parseIsoMs(shell.updatedAt),
    parseIsoMs(shell.latestUserMessageAt),
    parseIsoMs(shell.createdAt),
  );
  const record: RustShellCardRecord = {
    machineId: rustShellScopedMachineId(envId, nodeId),
    threadId: rawThreadId,
    projectId: canonicalProjectId,
    parentThreadId: shell.lineage?.parentThreadId ?? null,
    launcherKey,
    isRoot,
    priorityFlags,
    title: shell.title ?? "",
    status: running ? "running" : needsYou ? "waiting" : "idle",
    running,
    needsYou,
    archived,
    updatedAtMs,
    cardSeq: 0,
  };
  if (canUseCache) {
    projectedRecordCache.set(shell, record);
  }
  return record;
}

interface LiveIndexSyncState {
  readonly tracked: Map<string, EnvironmentThreadShell>;
  readonly keys: Map<string, RustShellCardKey>;
  lastClearRevision: number;
  queue: Promise<void>;
}

const liveIndexSyncByStore = new WeakMap<object, LiveIndexSyncState>();

/**
 * Incrementally syncs live UI `EnvironmentThreadShell` changes into the active Rust index
 * independently of 15s-throttled resumable baselines and partial-project baseline clears.
 * Unchanged shell references are skipped in O(1) with 0 Rust writes; resets tracking whenever
 * `store.getClearRevision()` advances after an explicit environment or global clear.
 */
export function syncLiveShellThreadsToRustIndex(
  store: Pick<
    ActiveRustShellStore,
    "native" | "bumpRevision" | "getClearRevision" | "getClearedEnvironmentsSince"
  > & {
    readonly cardSync?: ActiveRustShellStore["cardSync"];
  },
  threads: ReadonlyArray<EnvironmentThreadShell>,
  options?: { readonly nowMs?: number },
): Promise<boolean> {
  let state = liveIndexSyncByStore.get(store);
  if (state === undefined) {
    state = {
      tracked: new Map(),
      keys: new Map(),
      lastClearRevision: store.getClearRevision?.() ?? 0,
      queue: Promise.resolve(),
    };
    liveIndexSyncByStore.set(store, state);
  }
  const st = state;
  // Capture clearRevision SYNCHRONOUSLY at submission time so any clear triggered before this
  // queued sync starts (or while it runs) aborts stale inserts before they touch SQLite.
  const submittedClearRev = store.getClearRevision?.() ?? 0;
  const evictClearedTracking = (targetRev: number) => {
    const scope = store.getClearedEnvironmentsSince?.(st.lastClearRevision) ?? "all";
    if (scope === "all") {
      st.tracked.clear();
      st.keys.clear();
    } else if (scope.size > 0) {
      for (const [k, cardKey] of [...st.keys.entries()]) {
        const owner = parseRustShellScopedMachineId(cardKey.machineId)?.environmentId ?? cardKey.machineId;
        if (scope.has(owner)) {
          st.tracked.delete(k);
          st.keys.delete(k);
        }
      }
    }
    st.lastClearRevision = targetRev;
  };
  const run = async (): Promise<boolean> => {
    const isStaleClear = (): boolean => {
      const current = store.getClearRevision?.() ?? 0;
      if (current === submittedClearRev) return false;
      evictClearedTracking(current);
      return true;
    };
    if (isStaleClear()) return false;
    if (submittedClearRev !== st.lastClearRevision) {
      evictClearedTracking(submittedClearRev);
    }
    const upserts: Array<RustShellCardRecord> = [];
    const upsertMeta: Array<{ readonly k: string; readonly shell: EnvironmentThreadShell; readonly cardKey: RustShellCardKey }> = [];
    const seen = new Set<string>();
    const nextTracked = new Map<string, EnvironmentThreadShell>();
    const nextKeys = new Map<string, RustShellCardKey>();

    for (const shell of threads) {
      const k = canonicalThreadLookupKey(String(shell.environmentId), String(shell.id));
      seen.add(k);
      nextTracked.set(k, shell);
      if (
        st.tracked.get(k) === shell &&
        st.keys.has(k) &&
        (options?.nowMs === undefined || shell.snoozedUntil == null)
      ) {
        nextKeys.set(k, st.keys.get(k)!);
        continue;
      }
      const record = projectLiveShellToRustCard(shell, options?.nowMs);
      const cardKey = { machineId: record.machineId, threadId: record.threadId };
      nextKeys.set(k, cardKey);
      upserts.push(record);
      upsertMeta.push({ k, shell, cardKey });
    }

    const deletes: Array<RustShellCardKey> = [];
    const deleteMeta: Array<{ readonly k: string; readonly cardKey: RustShellCardKey }> = [];
    for (const [k, cardKey] of st.keys) {
      if (!seen.has(k)) {
        deletes.push(cardKey);
        deleteMeta.push({ k, cardKey });
      }
    }

    if (upserts.length === 0 && deletes.length === 0) return false;

    if (store.cardSync?.upsertLiveCards !== undefined) {
      // Group live upserts/deletes & tracking mutations by `environmentId` in a single O(changed)
      // pass (zero nested full-map scans) so `clearActiveRustShellEnvironment` removes 100% of
      // live-only cards and unrelated environment clears never leave committed cards untracked.
      const upsertsByEnv = new Map<string, Array<RustShellCardRecord>>();
      const upsertMetaByEnv = new Map<
        string,
        Array<{ readonly k: string; readonly shell: EnvironmentThreadShell; readonly cardKey: RustShellCardKey }>
      >();
      const deletesByEnv = new Map<string, Array<RustShellCardKey>>();
      const deleteKeysByEnv = new Map<string, Array<string>>();
      const envIds = new Set<string>();
      const ownerOf = (machineId: string) =>
        parseRustShellScopedMachineId(machineId)?.environmentId ?? machineId;
      for (let i = 0; i < upserts.length; i += 1) {
        const card = upserts[i]!;
        const meta = upsertMeta[i]!;
        const envId = String(meta.shell.environmentId);
        envIds.add(envId);
        const list = upsertsByEnv.get(envId);
        if (list !== undefined) list.push(card);
        else upsertsByEnv.set(envId, [card]);
        const metaList = upsertMetaByEnv.get(envId);
        if (metaList !== undefined) metaList.push(meta);
        else upsertMetaByEnv.set(envId, [meta]);
      }
      for (let i = 0; i < deletes.length; i += 1) {
        const key = deletes[i]!;
        const meta = deleteMeta[i]!;
        const envId = ownerOf(key.machineId);
        envIds.add(envId);
        const list = deletesByEnv.get(envId);
        if (list !== undefined) list.push(key);
        else deletesByEnv.set(envId, [key]);
        const kList = deleteKeysByEnv.get(envId);
        if (kList !== undefined) kList.push(meta.k);
        else deleteKeysByEnv.set(envId, [meta.k]);
      }
      for (const envId of envIds) {
        if (isStaleClear()) return false;
        const outcome = await store.cardSync.upsertLiveCards(
          envId,
          upsertsByEnv.get(envId) ?? [],
          deletesByEnv.get(envId) ?? [],
          false,
          submittedClearRev,
        );
        if (outcome.status !== "saved") {
          isStaleClear();
          return false;
        }
        // Apply O(changed for envId) tracking mutations immediately so an unrelated environment
        // clear aborting a later iteration never leaves this environment's committed cards untracked.
        for (const entry of upsertMetaByEnv.get(envId) ?? []) {
          st.keys.set(entry.k, entry.cardKey);
          st.tracked.set(entry.k, entry.shell);
        }
        for (const delKey of deleteKeysByEnv.get(envId) ?? []) {
          st.keys.delete(delKey);
          st.tracked.delete(delKey);
        }
        if (isStaleClear()) return false;
      }
    } else {
      for (let i = 0; i < upserts.length; i += RUST_SHELL_MAX_CARDS_PER_TX) {
        if (isStaleClear()) return false;
        const outcome = await store.native.upsertShellCards(
          upserts.slice(i, i + RUST_SHELL_MAX_CARDS_PER_TX),
          false,
        );
        if (isStaleClear()) return false;
        if (outcome.status !== "saved") return false;
      }
      for (let i = 0; i < deletes.length; i += RUST_SHELL_MAX_CARDS_PER_TX) {
        if (isStaleClear()) return false;
        const outcome = await store.native.deleteShellCards(
          deletes.slice(i, i + RUST_SHELL_MAX_CARDS_PER_TX),
          false,
        );
        if (isStaleClear()) return false;
        if (outcome.status !== "saved") return false;
      }
      store.bumpRevision();
    }
    if (isStaleClear()) return false;

    st.tracked.clear();
    for (const [k, v] of nextTracked) st.tracked.set(k, v);
    st.keys.clear();
    for (const [k, v] of nextKeys) st.keys.set(k, v);
    return true;
  };
  const next = st.queue.then(run);
  st.queue = next.then(
    () => undefined,
    () => undefined,
  );
  return next;
}
