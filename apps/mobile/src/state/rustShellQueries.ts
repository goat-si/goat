/**
 * Pure Rust `CardIndexes` / `goat2-client-cache` UI query, live incremental index sync, and
 * O(machines) summary helpers for mobile thread lists and fleet machine counts.
 *
 * Zero React Native or Effect runtime imports so isolated Vite+ hook suites stay fast and clean.
 */

import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "@goat2/client";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { isSideChatThread, type EnvironmentId, type ProjectId } from "@goat2/contracts";

import { parseRemoteMachineKey, remoteMachineKey } from "../lib/fleetMachineKey";
import {
  RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE,
  RUST_PRIORITY_FLAG_NEEDS_YOU,
  RUST_PRIORITY_FLAG_PINNED,
  RUST_PRIORITY_FLAG_PROVIDER_WAIT,
  RUST_PRIORITY_FLAG_REMOTE_DELEGATED,
  RUST_PRIORITY_FLAG_RUNNING,
  RUST_PRIORITY_FLAG_UNREAD,
  RUST_PRIORITY_FLAG_WOKE,
  RUST_PRIORITY_RESCUE_MASK,
  RUST_SHELL_DEFAULT_PAGE_LIMIT,
  RUST_SHELL_MAX_CARDS_PER_TX,
  RUST_SHELL_MAX_PAGE_LIMIT,
  effectiveRustPriorityFlags,
  isRustCardRoot,
  type ActiveRustShellStore,
  type RustCardQueryCursor,
  type RustCardQueryFilter,
  type RustLauncherCardSummary,
  type RustMachineCardSummary,
  type RustShellCardKey,
  type RustShellCardRecord,
  type RustShellSummary,
} from "../persistence/rustShellStore";
import { rustShellScopedMachineId } from "../persistence/shell-cold-index";

export interface RustShellProjectScopeRef {
  readonly environmentId: EnvironmentId;
  readonly projectId: ProjectId;
}

export interface RustThreadListQueryPage {
  /** Ordered page of thread shells resolved in O(page) from Rust `query_cards` / FTS5. */
  readonly pageThreads: ReadonlyArray<EnvironmentThreadShell>;
  /** Raw Rust card records returned by `query_cards`. */
  readonly cards: ReadonlyArray<RustShellCardRecord>;
  /** Next deterministic continuation cursor when `hasMore` is true. */
  readonly nextCursor: RustCardQueryCursor | null;
  readonly hasMore: boolean;
  /** True when Rust already filtered by machine/project/archived scope. */
  readonly scopeFiltered: boolean;
  /** True when Rust FTS5 / title index already applied `searchQuery`. */
  readonly searchFiltered: boolean;
  /** True when `pageThreads` are already ordered by Rust `(updatedAtMs DESC, threadId ASC)`. */
  readonly ordered: boolean;
  /** O(machines + launchers + projects) Rust summary fetched alongside page 1 (zero extra FFI round-trips). */
  readonly summary?: RustShellSummary | null;
  /** Per-launcher rollup map built from `summary.launchers` (`launcherKey -> RustLauncherCardSummary`). */
  readonly launcherRollup?: ReadonlyMap<string, RustLauncherCardSummary> | null;
}

export const EMPTY_RUST_THREAD_LIST_PAGE: RustThreadListQueryPage = Object.freeze({
  pageThreads: Object.freeze([]),
  cards: Object.freeze([]),
  nextCursor: null,
  hasMore: false,
  scopeFiltered: true,
  searchFiltered: false,
  ordered: true,
  summary: null,
  launcherRollup: null,
});

export interface RustShellMachineCountsSummary {
  readonly totalCards: number;
  readonly archivedCards: number;
  readonly totalRunning: number;
  readonly totalNeedsYou: number;
  /** Per-machine counts keyed by UI machine key (`environmentId` or `remoteMachineKey(envId, nodeId)`). */
  readonly byMachine: ReadonlyMap<string, RustMachineCardSummary>;
}

export const EMPTY_RUST_MACHINE_COUNTS: RustShellMachineCountsSummary = Object.freeze({
  totalCards: 0,
  archivedCards: 0,
  totalRunning: 0,
  totalNeedsYou: 0,
  byMachine: new Map<string, RustMachineCardSummary>(),
});

/** Canonical injective thread lookup key matching `@goat2/client-runtime/state/thread-search` `threadSearchMatchKey`. */
export function canonicalThreadLookupKey(environmentId: string, threadId: string): string {
  return JSON.stringify([environmentId, threadId]);
}

const threadByKeyCache = new WeakMap<
  ReadonlyArray<EnvironmentThreadShell>,
  ReadonlyMap<string, EnvironmentThreadShell>
>();

const launchChildrenByThreadMapCache = new WeakMap<
  ReadonlyMap<string, EnvironmentThreadShell>,
  ReadonlyMap<string, ReadonlyArray<EnvironmentThreadShell>>
>();

/** WeakMap-cached O(1) lookup map keyed by `canonicalThreadLookupKey(envId, threadId)`. */
export function buildThreadByKeyMap(
  threads: ReadonlyArray<EnvironmentThreadShell>,
): ReadonlyMap<string, EnvironmentThreadShell> {
  const cached = threadByKeyCache.get(threads);
  if (cached !== undefined) return cached;
  const map = new Map<string, EnvironmentThreadShell>();
  const launchChildren = new Map<string, Array<EnvironmentThreadShell>>();
  for (const thread of threads) {
    map.set(canonicalThreadLookupKey(String(thread.environmentId), String(thread.id)), thread);
    const launcher = thread.source?.launchedBy;
    if (launcher !== undefined) {
      const launcherKey = `${launcher.environmentId ?? thread.environmentId}:${launcher.threadId}`;
      const bucket = launchChildren.get(launcherKey);
      if (bucket !== undefined) bucket.push(thread);
      else launchChildren.set(launcherKey, [thread]);
    }
  }
  threadByKeyCache.set(threads, map);
  launchChildrenByThreadMapCache.set(map, launchChildren);
  return map;
}

/** O(1) lookup of the pre-indexed `launcherKey -> launched children` map built alongside `buildThreadByKeyMap`. */
export function getLaunchChildrenByLauncherKey(
  threadByKey: ReadonlyMap<string, EnvironmentThreadShell>,
): ReadonlyMap<string, ReadonlyArray<EnvironmentThreadShell>> | null {
  return launchChildrenByThreadMapCache.get(threadByKey) ?? null;
}

/** Parses an injective Rust `machineId` tuple (`JSON.stringify([environmentId, nodeId])`). */
export function parseRustShellScopedMachineId(
  scopedMachineId: string,
): { readonly environmentId: string; readonly nodeId: string } | null {
  if (!scopedMachineId.startsWith("[")) return null;
  try {
    const parsed: unknown = JSON.parse(scopedMachineId);
    if (
      Array.isArray(parsed) &&
      parsed.length === 2 &&
      typeof parsed[0] === "string" &&
      typeof parsed[1] === "string" &&
      parsed[0].length > 0 &&
      parsed[1].length > 0
    ) {
      return { environmentId: parsed[0], nodeId: parsed[1] };
    }
  } catch {
    // Plain non-tuple machine ID.
  }
  return null;
}

/** Maps a UI machine selector (`envId` or `goat2-fleet-remote:<env>:<node>`) to Rust's tuple `machineId`. */
export function resolveRustShellMachineId(environmentId: EnvironmentId | null): string | null {
  if (environmentId === null) return null;
  const remote = parseRemoteMachineKey(environmentId);
  if (remote !== null) {
    return rustShellScopedMachineId(remote.environmentId, remote.nodeId);
  }
  return rustShellScopedMachineId(String(environmentId), String(environmentId));
}

/** Maps a Rust `shell_cards.machine_id` back to the mobile UI machine key. */
export function resolveUiMachineKeyFromRustMachineId(scopedMachineId: string): string {
  const parsed = parseRustShellScopedMachineId(scopedMachineId);
  if (parsed === null) return scopedMachineId;
  if (parsed.environmentId === parsed.nodeId) return parsed.environmentId;
  return String(remoteMachineKey(parsed.environmentId as EnvironmentId, parsed.nodeId));
}

/**
 * Maps a `RustShellCardRecord` primary key `(machineId, threadId)` to the canonical UI lookup key
 * (`JSON.stringify([environmentId, uiThreadId])`, matching `threadSearchMatchKey`).
 */
export function resolveRustCardShellKey(
  card: Pick<RustShellCardRecord, "machineId" | "threadId">,
): string {
  const parsed = parseRustShellScopedMachineId(card.machineId);
  if (parsed === null) {
    return canonicalThreadLookupKey(card.machineId, card.threadId);
  }
  if (parsed.environmentId === parsed.nodeId || card.threadId.startsWith("goat2-remote:")) {
    return canonicalThreadLookupKey(parsed.environmentId, card.threadId);
  }
  return canonicalThreadLookupKey(
    parsed.environmentId,
    encodeRemoteMachineThreadId(parsed.nodeId, card.threadId),
  );
}

/** Projects a single UI project filter ref into Rust `machineId` + canonical projected `projectId`. */
export function resolveRustProjectFilter(
  ref: RustShellProjectScopeRef,
): { readonly machineId: string; readonly projectId: string } {
  const remote = decodeRemoteMachineThreadId(String(ref.projectId));
  if (remote !== null) {
    return {
      machineId: rustShellScopedMachineId(String(ref.environmentId), remote.nodeId),
      projectId: remote.threadId,
    };
  }
  return {
    machineId: rustShellScopedMachineId(String(ref.environmentId), String(ref.environmentId)),
    projectId: String(ref.projectId),
  };
}

/** Projects a Rust `shell_summary` (O(machines)) into a Map keyed by mobile UI machine keys. */
export function mapRustSummaryToMachineCounts(
  summary: RustShellSummary,
): RustShellMachineCountsSummary {
  const byMachine = new Map<string, RustMachineCardSummary>();
  for (const machine of summary.machines) {
    const uiKey = resolveUiMachineKeyFromRustMachineId(machine.machineId);
    const existing = byMachine.get(uiKey);
    if (existing === undefined) {
      byMachine.set(uiKey, { ...machine, machineId: uiKey });
    } else {
      byMachine.set(uiKey, {
        machineId: uiKey,
        totalCards: existing.totalCards + machine.totalCards,
        archivedCards: existing.archivedCards + machine.archivedCards,
        runningCards: existing.runningCards + machine.runningCards,
        needsYouCards: existing.needsYouCards + machine.needsYouCards,
        ...(existing.rootCards !== undefined || machine.rootCards !== undefined
          ? { rootCards: (existing.rootCards ?? 0) + (machine.rootCards ?? 0) }
          : {}),
        latestUpdatedAtMs: Math.max(existing.latestUpdatedAtMs, machine.latestUpdatedAtMs),
      });
    }
  }
  return {
    totalCards: summary.totalCards,
    archivedCards: summary.archivedCards,
    totalRunning: summary.totalRunning,
    totalNeedsYou: summary.totalNeedsYou,
    byMachine,
  };
}

/** Reads O(machines) shell counts from Rust `shell_summary`. */
export async function summarizeRustShellMachines(
  store: Pick<ActiveRustShellStore, "query">,
): Promise<RustShellMachineCountsSummary> {
  const summary = await store.query.shellSummary();
  return mapRustSummaryToMachineCounts(summary);
}

/**
 * Merges O(machines) Rust `shell_summary` counts into non-live fleet machine summaries without
 * scanning per-thread arrays. Authoritative Rust zero counts are recorded in `rustCountedIds` so
 * stale `hotShellSnapshot` rows never overwrite confirmed Rust zeroes.
 */
export function applyRustShellMachineCountsToSummaries<
  T extends {
    readonly environmentId: EnvironmentId;
    readonly waitingCount: number;
    readonly runningCount: number;
    readonly hostCounted?: boolean;
    readonly status?: string;
  },
>(
  summaries: ReadonlyArray<T>,
  options: {
    readonly liveMachineIds: ReadonlySet<string>;
    readonly rustMachineCounts: RustShellMachineCountsSummary | null;
  },
): ReadonlyArray<T> {
  const byMachine = options.rustMachineCounts?.byMachine;
  if (byMachine === undefined || byMachine.size === 0) return summaries;
  let changed = false;
  const merged = summaries.map((summary) => {
    const id = String(summary.environmentId);
    if (options.liveMachineIds.has(id) || summary.hostCounted || summary.status === "switched_off") {
      return summary;
    }
    const counts = byMachine.get(id);
    if (counts === undefined) return summary;
    const nextWaiting = summary.waitingCount > 0 ? summary.waitingCount : counts.needsYouCards;
    const nextRunning = summary.runningCount > 0 ? summary.runningCount : counts.runningCards;
    if (nextWaiting === summary.waitingCount && nextRunning === summary.runningCount) {
      return summary;
    }
    changed = true;
    return { ...summary, waitingCount: nextWaiting, runningCount: nextRunning };
  });
  return changed ? merged : summaries;
}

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

/**
 * Builds the `RustCardQueryFilter` for a mobile thread list view. Returns `null` when machine and
 * single-project scopes are disjoint (empty intersection, never combining machine A with project B).
 */
export function buildRustThreadListFilter(input: {
  readonly environmentId: EnvironmentId | null;
  readonly projectRefs?: ReadonlyArray<RustShellProjectScopeRef> | null;
  readonly searchQuery: string;
  readonly needsYou?: boolean | null;
  readonly running?: boolean | null;
  readonly rootOnly?: boolean | null;
  readonly priorityOnly?: boolean | null;
  readonly launcherKey?: string | null;
  readonly rawMachineId?: string | null;
}): RustCardQueryFilter | null {
  const trimmedSearch = input.searchQuery.trim();
  const singleProject =
    input.projectRefs != null && input.projectRefs.length === 1
      ? resolveRustProjectFilter(input.projectRefs[0]!)
      : null;
  const requestedMachineId =
    input.rawMachineId !== undefined
      ? input.rawMachineId
      : resolveRustShellMachineId(input.environmentId);
  if (
    requestedMachineId !== null &&
    singleProject !== null &&
    requestedMachineId !== singleProject.machineId
  ) {
    return null;
  }
  const machineId = requestedMachineId ?? singleProject?.machineId ?? null;
  return {
    archived: false,
    ...(machineId !== null ? { machineId } : {}),
    ...(singleProject !== null ? { projectId: singleProject.projectId } : {}),
    ...(trimmedSearch.length > 0 ? { searchQuery: trimmedSearch } : {}),
    ...(input.needsYou != null ? { needsYou: input.needsYou } : {}),
    ...(input.running != null ? { running: input.running } : {}),
    ...(input.rootOnly != null ? { rootOnly: input.rootOnly } : {}),
    ...(input.priorityOnly != null ? { priorityOnly: input.priorityOnly } : {}),
    ...(input.launcherKey != null ? { launcherKey: input.launcherKey } : {}),
  };
}

function compareRustCardsDesc(
  a: RustShellCardRecord,
  b: RustShellCardRecord,
  exactFoldedQuery = "",
): number {
  if (exactFoldedQuery.length > 0) {
    const aExact = a.title.toLowerCase() === exactFoldedQuery ? 0 : 1;
    const bExact = b.title.toLowerCase() === exactFoldedQuery ? 0 : 1;
    if (aExact !== bExact) return aExact - bExact;
  }
  if (a.updatedAtMs !== b.updatedAtMs) return b.updatedAtMs - a.updatedAtMs;
  if (a.threadId !== b.threadId) return a.threadId < b.threadId ? -1 : 1;
  if (a.machineId !== b.machineId) return a.machineId < b.machineId ? -1 : 1;
  return 0;
}

function cursorFromCard(card: RustShellCardRecord): RustCardQueryCursor {
  return {
    updatedAtMs: card.updatedAtMs,
    threadId: card.threadId,
    machineId: card.machineId,
  };
}

/** Fetches up to `targetLimit` cards from Rust, walking `nextCursor` across 256-row native pages. */
async function queryPagedCardsFromRust(
  query: ActiveRustShellStore["query"],
  filter: RustCardQueryFilter,
  initialCursor: RustCardQueryCursor | null,
  targetLimit: number,
): Promise<{
  readonly cards: ReadonlyArray<RustShellCardRecord>;
  readonly nextCursor: RustCardQueryCursor | null;
  readonly hasMore: boolean;
}> {
  const goal = Math.max(1, Math.floor(targetLimit));
  const collected: Array<RustShellCardRecord> = [];
  let cursor = initialCursor;
  let hasMore = false;

  while (collected.length < goal) {
    const remaining = goal - collected.length;
    const chunkLimit = Math.min(RUST_SHELL_MAX_PAGE_LIMIT, remaining);
    const page = await query.queryCards(filter, cursor, chunkLimit);
    collected.push(...page.cards);
    cursor = page.nextCursor ?? null;
    hasMore = page.hasMore;
    if (!page.hasMore || cursor === null || page.cards.length === 0) break;
  }

  return { cards: collected, nextCursor: hasMore ? cursor : null, hasMore };
}

const ACTIVE_CHILD_UNFOLD_MASK =
  RUST_PRIORITY_FLAG_NEEDS_YOU |
  RUST_PRIORITY_FLAG_RUNNING |
  RUST_PRIORITY_FLAG_UNREAD |
  RUST_PRIORITY_FLAG_WOKE |
  RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE |
  RUST_PRIORITY_FLAG_PROVIDER_WAIT;

const LIFT_BIT_ATTENTION = 1 << 0;
const LIFT_BIT_WORKING = 1 << 1;
const LIFT_BIT_UNSEEN = 1 << 2;

const MAX_ANCESTOR_WALK_DEPTH = 16;
const SNOOZED_LAUNCHER_ACTIVE_CHILDREN_CAP = 50;
const DEFAULT_LAUNCHER_CHILDREN_LIMIT = 25;

/** Parses a `launcherKey` (`"<envId>:<uiThreadId>"`) into its Rust PK and canonical lookup key. */
export function parseLauncherKeyToCardKey(launcherKey: string): {
  readonly environmentId: string;
  readonly uiThreadId: string;
  readonly cardKey: RustShellCardKey;
  readonly lookupKey: string;
} | null {
  const sep = launcherKey.indexOf(":");
  if (sep <= 0 || sep >= launcherKey.length - 1) return null;
  const environmentId = launcherKey.slice(0, sep);
  const uiThreadId = launcherKey.slice(sep + 1);
  const remote = decodeRemoteMachineThreadId(uiThreadId);
  const machineId = remote
    ? rustShellScopedMachineId(environmentId, remote.nodeId)
    : rustShellScopedMachineId(environmentId, environmentId);
  const threadId = remote ? remote.threadId : uiThreadId;
  return {
    environmentId,
    uiThreadId,
    cardKey: { machineId, threadId },
    lookupKey: canonicalThreadLookupKey(environmentId, uiThreadId),
  };
}

/** Computes total non-archived root cards in SQLite for the active view scope from `shellSummary()`. */
export function computeRustScopeTotalRoots(
  summary: RustShellSummary | null | undefined,
  scope: {
    readonly environmentId: EnvironmentId | null;
    readonly projectRefs?: ReadonlyArray<RustShellProjectScopeRef> | null;
  },
): number | null {
  if (summary == null || summary.totalRoots === undefined) return null;
  const machineOverride = resolveRustShellMachineId(scope.environmentId);
  if (scope.projectRefs != null && scope.projectRefs.length > 0) {
    const allowed = new Set<string>();
    for (const ref of scope.projectRefs) {
      const scoped = resolveRustProjectFilter(ref);
      if (machineOverride !== null && scoped.machineId !== machineOverride) continue;
      allowed.add(`${scoped.machineId}\0${scoped.projectId}`);
    }
    if (allowed.size === 0) return 0;
    let total = 0;
    for (const proj of summary.projects ?? []) {
      if (allowed.has(`${proj.machineId}\0${proj.projectId}`)) {
        total += proj.rootCards;
      }
    }
    return total;
  }
  if (scope.environmentId !== null) {
    const uiKey = String(scope.environmentId);
    let total = 0;
    for (const machine of summary.machines) {
      if (
        machine.machineId === machineOverride ||
        resolveUiMachineKeyFromRustMachineId(machine.machineId) === uiKey
      ) {
        total += machine.rootCards ?? 0;
      }
    }
    return total;
  }
  return summary.totalRoots;
}

/** Counts unique root cards loaded in a Rust page that match the active machine/project scope. */
export function countLoadedRustRootsInScope(
  cards: ReadonlyArray<RustShellCardRecord>,
  scope: {
    readonly environmentId: EnvironmentId | null;
    readonly projectRefs?: ReadonlyArray<RustShellProjectScopeRef> | null;
  },
): number {
  const machineOverride = resolveRustShellMachineId(scope.environmentId);
  let allowedProjects: Set<string> | null = null;
  if (scope.projectRefs != null && scope.projectRefs.length > 0) {
    allowedProjects = new Set<string>();
    for (const ref of scope.projectRefs) {
      const scoped = resolveRustProjectFilter(ref);
      if (machineOverride !== null && scoped.machineId !== machineOverride) continue;
      allowedProjects.add(`${scoped.machineId}\0${scoped.projectId}`);
    }
    if (allowedProjects.size === 0) return 0;
  }
  const seen = new Set<string>();
  for (const card of cards) {
    if (card.archived || !isRustCardRoot(card)) continue;
    if (machineOverride !== null && card.machineId !== machineOverride) continue;
    if (allowedProjects !== null && !allowedProjects.has(`${card.machineId}\0${card.projectId}`)) {
      continue;
    }
    seen.add(`${card.machineId}\0${card.threadId}`);
  }
  return seen.size;
}

/**
 * Lazily queries one active-first page of children for an expanded launcher group via SQLite's
 * `launcher_key` index (`needsYou` -> `running`/`wait` -> `unread`/`woke` -> `quiet`, 25 at a time).
 */
export async function queryRustLauncherChildrenPage(
  store: Pick<ActiveRustShellStore, "query">,
  input: {
    readonly launcherKey: string;
    readonly cursor?: RustCardQueryCursor | null;
    readonly limit?: number;
    readonly threadByKey: ReadonlyMap<string, EnvironmentThreadShell>;
    readonly decodeColdCard?: (card: RustShellCardRecord) => EnvironmentThreadShell | null;
  },
): Promise<{
  readonly threads: ReadonlyArray<EnvironmentThreadShell>;
  readonly cards: ReadonlyArray<RustShellCardRecord>;
  readonly nextCursor: RustCardQueryCursor | null;
  readonly hasMore: boolean;
}> {
  const limit = Math.max(1, Math.floor(input.limit ?? DEFAULT_LAUNCHER_CHILDREN_LIMIT));
  const page = await queryPagedCardsFromRust(
    store.query,
    { archived: false, launcherKey: input.launcherKey },
    input.cursor ?? null,
    limit,
  );
  const filteredCards: Array<RustShellCardRecord> = [];
  const threads: Array<EnvironmentThreadShell> = [];
  const seenKeys = new Set<string>();
  for (const card of page.cards) {
    // Defensive guard against legacy v2 native binaries that ignore the `launcherKey` filter.
    if (card.launcherKey !== undefined && card.launcherKey !== input.launcherKey) continue;
    filteredCards.push(card);
    const key = resolveRustCardShellKey(card);
    if (seenKeys.has(key)) continue;
    const shell = input.threadByKey.get(key) ?? input.decodeColdCard?.(card) ?? null;
    if (shell !== null) {
      seenKeys.add(key);
      threads.push(shell);
    }
  }
  return {
    threads,
    cards: filteredCards,
    nextCursor: page.nextCursor,
    hasMore: page.hasMore,
  };
}

function buildLauncherRollupMap(
  summary: RustShellSummary | null | undefined,
): Map<string, RustLauncherCardSummary> | null {
  if (summary?.launchers === undefined) return null;
  const map = new Map<string, RustLauncherCardSummary>();
  for (const entry of summary.launchers) {
    map.set(entry.launcherKey, entry);
  }
  return map;
}

function rollupLiftBits(entry: RustLauncherCardSummary): number {
  let bits = 0;
  if (entry.needsYouCards > 0 || entry.liftedAttention === true) bits |= LIFT_BIT_ATTENTION;
  if (entry.liftRunningCards > 0 || entry.liftedWorking === true) bits |= LIFT_BIT_WORKING;
  if (entry.unreadCards > 0 || entry.liftedUnseen === true) bits |= LIFT_BIT_UNSEEN;
  return bits;
}

function launcherRollupIsActive(entry: RustLauncherCardSummary): boolean {
  return rollupLiftBits(entry) !== 0;
}

/**
 * Resolves the enclosing row key for a hidden subagent owner (`!isRoot`, no `launcherKey`,
 * non-empty `parentThreadId`) so trees launched by a subagent rescue and lift their owning root.
 */
function resolveHiddenOwnerLauncherKey(card: RustShellCardRecord): string | null {
  if (isRustCardRoot(card) || (card.launcherKey != null && card.launcherKey.length > 0)) {
    return null;
  }
  const parentId = card.parentThreadId;
  if (parentId == null || parentId.length === 0) return null;
  const parsed = parseRustShellScopedMachineId(card.machineId);
  if (parsed === null) {
    return `${card.machineId}:${parentId}`;
  }
  const uiParentThreadId =
    parsed.environmentId !== parsed.nodeId && !parentId.startsWith("goat2-remote:")
      ? encodeRemoteMachineThreadId(parsed.nodeId, parentId)
      : parentId;
  return `${parsed.environmentId}:${uiParentThreadId}`;
}

function mergePropagatedLift(
  launcherRollup: Map<string, RustLauncherCardSummary>,
  parentLk: string,
  bits: number,
  latestUpdatedAtMs: number,
): void {
  const addAttention = (bits & LIFT_BIT_ATTENTION) !== 0;
  const addWorking = (bits & LIFT_BIT_WORKING) !== 0;
  const addUnseen = (bits & LIFT_BIT_UNSEEN) !== 0;
  if (!addAttention && !addWorking && !addUnseen) return;
  const existing = launcherRollup.get(parentLk);
  if (existing !== undefined) {
    const nextAttention = existing.liftedAttention === true || addAttention;
    const nextWorking = existing.liftedWorking === true || addWorking;
    const nextUnseen = existing.liftedUnseen === true || addUnseen;
    if (
      nextAttention === (existing.liftedAttention === true) &&
      nextWorking === (existing.liftedWorking === true) &&
      nextUnseen === (existing.liftedUnseen === true)
    ) {
      return;
    }
    launcherRollup.set(parentLk, {
      ...existing,
      ...(nextAttention ? { liftedAttention: true } : {}),
      ...(nextWorking ? { liftedWorking: true } : {}),
      ...(nextUnseen ? { liftedUnseen: true } : {}),
    });
  } else {
    launcherRollup.set(parentLk, {
      launcherKey: parentLk,
      totalCards: 0,
      runningCards: 0,
      needsYouCards: 0,
      unreadCards: 0,
      liftRunningCards: 0,
      latestUpdatedAtMs,
      ...(addAttention ? { liftedAttention: true } : {}),
      ...(addWorking ? { liftedWorking: true } : {}),
      ...(addUnseen ? { liftedUnseen: true } : {}),
    });
  }
}

/**
 * Queries a cursor-paged slice of thread cards from Rust `CardIndexes` / `query_cards` (B-tree +
 * FTS5), supporting limits > 256 via cursor chaining and deterministic multi-project continuation
 * cursors, and resolves each card via O(1) lookup (`O(page)` JS work, zero O(N) scans).
 */
export async function queryRustShellThreadPage(
  store: Pick<ActiveRustShellStore, "query">,
  input: {
    readonly environmentId: EnvironmentId | null;
    readonly projectRefs?: ReadonlyArray<RustShellProjectScopeRef> | null;
    readonly searchQuery: string;
    readonly cursor?: RustCardQueryCursor | null;
    readonly limit?: number;
    readonly needsYou?: boolean | null;
    readonly running?: boolean | null;
    readonly rawMachineId?: string | null;
    readonly threadByKey: ReadonlyMap<string, EnvironmentThreadShell>;
    readonly decodeColdCard?: (card: RustShellCardRecord) => EnvironmentThreadShell | null;
  },
): Promise<RustThreadListQueryPage> {
  const limit = Math.max(1, Math.floor(input.limit ?? RUST_SHELL_DEFAULT_PAGE_LIMIT));
  const trimmedSearch = input.searchQuery.trim();
  const projectRefs = input.projectRefs ?? null;
  const isBrowseMode = trimmedSearch.length === 0 && input.needsYou == null && input.running == null;

  const singleProjectFilter =
    projectRefs !== null && projectRefs.length === 1
      ? resolveRustProjectFilter(projectRefs[0]!)
      : null;
  const machineFilter =
    input.rawMachineId !== undefined
      ? input.rawMachineId
      : resolveRustShellMachineId(input.environmentId) ?? singleProjectFilter?.machineId ?? null;

  let cards: ReadonlyArray<RustShellCardRecord> = [];
  let nextCursor: RustCardQueryCursor | null = null;
  let hasMore = false;
  let ordered = true;
  let scopeDisjoint = false;
  let summary: RustShellSummary | null = null;

  // Determine disjointness upfront so disjoint scopes skip summary/priority work completely.
  let multiMatchingRefs: Array<{ readonly machineId: string; readonly projectId: string }> | null =
    null;
  let singleFilter: RustCardQueryFilter | null = null;
  if (projectRefs !== null && projectRefs.length > 1) {
    const machineOverride =
      input.rawMachineId !== undefined
        ? input.rawMachineId
        : resolveRustShellMachineId(input.environmentId);
    multiMatchingRefs = projectRefs
      .map((ref) => resolveRustProjectFilter(ref))
      .filter((scoped) => machineOverride === null || scoped.machineId === machineOverride);
    if (multiMatchingRefs.length === 0) scopeDisjoint = true;
  } else {
    singleFilter = buildRustThreadListFilter({
      ...input,
      ...(isBrowseMode ? { rootOnly: true } : {}),
    });
    if (singleFilter === null) scopeDisjoint = true;
  }

  const runPrimaryPage = async () => {
    if (scopeDisjoint) return;
    if (multiMatchingRefs !== null) {
      const pages = await Promise.all(
        multiMatchingRefs.map((scoped) =>
          queryPagedCardsFromRust(
            store.query,
            {
              archived: false,
              machineId: scoped.machineId,
              projectId: scoped.projectId,
              ...(isBrowseMode ? { rootOnly: true } : {}),
              ...(trimmedSearch.length > 0 ? { searchQuery: trimmedSearch } : {}),
              ...(input.needsYou != null ? { needsYou: input.needsYou } : {}),
              ...(input.running != null ? { running: input.running } : {}),
            },
            input.cursor ?? null,
            limit + 1,
          ),
        ),
      );
      const deduped = new Map<string, RustShellCardRecord>();
      let anySubHasMore = false;
      for (const page of pages) {
        if (page.hasMore) anySubHasMore = true;
        for (const card of page.cards) {
          deduped.set(`${card.machineId}\0${card.threadId}`, card);
        }
      }
      const foldedSearch = trimmedSearch.toLowerCase();
      const merged = [...deduped.values()].sort((a, b) =>
        compareRustCardsDesc(a, b, foldedSearch),
      );
      hasMore = merged.length > limit || anySubHasMore;
      cards = merged.slice(0, limit);
      const lastCard = cards[cards.length - 1];
      nextCursor = hasMore && lastCard !== undefined ? cursorFromCard(lastCard) : null;
      ordered = true;
    } else if (singleFilter !== null) {
      const page = await queryPagedCardsFromRust(
        store.query,
        singleFilter,
        input.cursor ?? null,
        limit,
      );
      cards = page.cards;
      nextCursor = page.nextCursor;
      hasMore = page.hasMore;
    }
  };

  // On browse mode, batch `shellSummary()` (and v3 `priorityOnly` on page 1 when `getShellCards`
  // signals v3 native support) in parallel with Page 1 — zero extra sequential round-trips!
  const hasV3DirectHint = typeof store.query.getShellCards === "function";
  let priorityCards: ReadonlyArray<RustShellCardRecord> = [];

  if (!scopeDisjoint && isBrowseMode) {
    if (input.cursor == null && hasV3DirectHint) {
      const [, fetchedSummary, priorityPage] = await Promise.all([
        runPrimaryPage(),
        store.query.shellSummary(),
        queryPagedCardsFromRust(
          store.query,
          {
            archived: false,
            ...(machineFilter !== null ? { machineId: machineFilter } : {}),
            rootOnly: true,
            priorityOnly: true,
          },
          null,
          512,
        ),
      ]);
      summary = fetchedSummary;
      priorityCards = priorityPage.cards;
    } else {
      const [, fetchedSummary] = await Promise.all([
        runPrimaryPage(),
        store.query.shellSummary(),
      ]);
      summary = fetchedSummary;
      if (input.cursor == null) {
        const hasV3Summary =
          summary.totalRoots !== undefined || summary.launchers !== undefined;
        if (hasV3Summary) {
          const priorityPage = await queryPagedCardsFromRust(
            store.query,
            {
              archived: false,
              ...(machineFilter !== null ? { machineId: machineFilter } : {}),
              rootOnly: true,
              priorityOnly: true,
            },
            null,
            512,
          );
          priorityCards = priorityPage.cards;
        } else {
          // Graceful fallback for older v2 native binaries lacking `priorityOnly`/`totalRoots`.
          const [needsYouPage, runningPage] = await Promise.all([
            queryPagedCardsFromRust(
              store.query,
              {
                archived: false,
                ...(machineFilter !== null ? { machineId: machineFilter } : {}),
                needsYou: true,
              },
              null,
              512,
            ),
            queryPagedCardsFromRust(
              store.query,
              {
                archived: false,
                ...(machineFilter !== null ? { machineId: machineFilter } : {}),
                running: true,
              },
              null,
              512,
            ),
          ]);
          priorityCards = [...needsYouPage.cards, ...runningPage.cards];
        }
      }
    }
  } else {
    await runPrimaryPage();
  }

  const launcherRollup = buildLauncherRollupMap(summary);

  // Merge rescued priority cards + ancestor launcher roots + snoozed/settled launcher active children
  // on browse Page 1.
  if (!scopeDisjoint && isBrowseMode && input.cursor == null) {
    const seen = new Set(cards.map((c) => `${c.machineId}\0${c.threadId}`));
    const cardByPk = new Map<string, RustShellCardRecord>(
      cards.map((c) => [`${c.machineId}\0${c.threadId}`, c]),
    );
    const extra: Array<RustShellCardRecord> = [];

    const appendUniqueCard = (c: RustShellCardRecord) => {
      const k = `${c.machineId}\0${c.threadId}`;
      if (!seen.has(k)) {
        seen.add(k);
        cardByPk.set(k, c);
        extra.push(c);
      }
    };

    for (const c of priorityCards) {
      appendUniqueCard(c);
    }

    // O(active_launchers) Ancestor Launcher Root Rescue: ensure every quiet parent launcher (up to
    // depth 16, cycle-protected, including hidden subagent owners) whose folded descendants have
    // active/needsYou/unread work appears on Page 1 and receives subtree Priority lift without
    // polluting direct-child badge counts.
    if (launcherRollup !== null && launcherRollup.size > 0) {
      let frontier: Array<{
        readonly launcherKey: string;
        readonly bits: number;
        readonly latestUpdatedAtMs: number;
      }> = [];
      for (const entry of launcherRollup.values()) {
        const bits = rollupLiftBits(entry);
        if (bits !== 0) {
          frontier.push({
            launcherKey: entry.launcherKey,
            bits,
            latestUpdatedAtMs: entry.latestUpdatedAtMs,
          });
        }
      }
      const processedBits = new Map<string, number>();
      const resolvedCardCache = new Map<string, RustShellCardRecord>();
      for (let depth = 0; depth < MAX_ANCESTOR_WALK_DEPTH && frontier.length > 0; depth += 1) {
        const stepByKey = new Map<
          string,
          {
            readonly launcherKey: string;
            bits: number;
            latestUpdatedAtMs: number;
            readonly parsed: NonNullable<ReturnType<typeof parseLauncherKeyToCardKey>>;
          }
        >();
        for (const item of frontier) {
          const prevBits = processedBits.get(item.launcherKey) ?? 0;
          const newBits = item.bits & ~prevBits;
          if (newBits === 0) continue;
          const parsed = parseLauncherKeyToCardKey(item.launcherKey);
          if (parsed === null) continue;
          const existingStep = stepByKey.get(item.launcherKey);
          if (existingStep !== undefined) {
            existingStep.bits |= newBits;
            if (item.latestUpdatedAtMs > existingStep.latestUpdatedAtMs) {
              existingStep.latestUpdatedAtMs = item.latestUpdatedAtMs;
            }
          } else {
            stepByKey.set(item.launcherKey, {
              launcherKey: item.launcherKey,
              bits: newBits,
              latestUpdatedAtMs: item.latestUpdatedAtMs,
              parsed,
            });
          }
        }
        if (stepByKey.size === 0) break;
        const stepItems = [...stepByKey.values()];
        for (const item of stepItems) {
          processedBits.set(item.launcherKey, (processedBits.get(item.launcherKey) ?? 0) | item.bits);
        }

        // Resolve launcher records in O(1) from cache, already-loaded cards, or `threadByKey`,
        // batching any cold misses into a single `getShellCards` PK lookup.
        const missingKeys: Array<RustShellCardKey> = [];
        const missingByPk = new Map<string, string>();
        for (const { launcherKey, parsed } of stepItems) {
          if (resolvedCardCache.has(launcherKey)) continue;
          const pk = `${parsed.cardKey.machineId}\0${parsed.cardKey.threadId}`;
          const existing = cardByPk.get(pk);
          if (existing !== undefined) {
            resolvedCardCache.set(launcherKey, existing);
            continue;
          }
          const shell = input.threadByKey.get(parsed.lookupKey);
          if (shell !== undefined) {
            const projected = projectLiveShellToRustCard(shell);
            resolvedCardCache.set(launcherKey, projected);
            continue;
          }
          if (!missingByPk.has(pk)) {
            missingByPk.set(pk, launcherKey);
            missingKeys.push(parsed.cardKey);
          }
        }
        if (missingKeys.length > 0 && typeof store.query.getShellCards === "function") {
          const fetched = await store.query.getShellCards(missingKeys);
          for (const rec of fetched) {
            const pk = `${rec.machineId}\0${rec.threadId}`;
            const lk = missingByPk.get(pk);
            if (lk !== undefined) {
              resolvedCardCache.set(lk, rec);
            }
          }
        }

        const nextFrontier: Array<{
          readonly launcherKey: string;
          readonly bits: number;
          readonly latestUpdatedAtMs: number;
        }> = [];
        for (const { launcherKey, bits, latestUpdatedAtMs } of stepItems) {
          const card = resolvedCardCache.get(launcherKey);
          if (card === undefined || card.archived) continue;
          const directParentLk =
            card.launcherKey != null && card.launcherKey.length > 0 ? card.launcherKey : null;
          const parentLk = directParentLk ?? resolveHiddenOwnerLauncherKey(card);
          if (parentLk !== null && parentLk.length > 0 && parentLk !== launcherKey) {
            // Always merge propagated subtree lift urgency into `parentLk` even if already visited;
            // guard ONLY `nextFrontier` against cycles using monotonic bit tracking.
            mergePropagatedLift(launcherRollup, parentLk, bits, latestUpdatedAtMs);
            const parentProcessed = processedBits.get(parentLk) ?? 0;
            if ((bits & ~parentProcessed) !== 0) {
              nextFrontier.push({ launcherKey: parentLk, bits, latestUpdatedAtMs });
            }
          } else if (
            isRustCardRoot(card) &&
            (machineFilter === null || card.machineId === machineFilter)
          ) {
            appendUniqueCard(card);
          }
        }
        frontier = nextFrontier;
      }
    }

    if (extra.length > 0) {
      cards = [...cards, ...extra];
      ordered = false;
    }

    // Snoozed / settled launcher unfolding rescue: if a visible or rescued launcher root is
    // snoozed or settled AND has active/unread children in `launcherRollup`, query ONLY that
    // launcher's top active children via the `launcherKey` index so `staysFoldedUnderLauncher`
    // unfolds them cleanly without loading quiet children.
    if (launcherRollup !== null && launcherRollup.size > 0) {
      const launchersToUnfold: Array<string> = [];
      for (const card of cards) {
        if (card.archived || !isRustCardRoot(card)) continue;
        const shellKey = resolveRustCardShellKey(card);
        const shell = input.threadByKey.get(shellKey) ?? input.decodeColdCard?.(card) ?? null;
        if (shell === null) continue;
        if (shell.snoozedUntil == null && shell.settledOverride !== "settled") continue;
        const rowKey = `${shell.environmentId}:${shell.id}`;
        const rollup = launcherRollup.get(rowKey);
        if (rollup !== undefined && launcherRollupIsActive(rollup)) {
          launchersToUnfold.push(rowKey);
        }
      }
      if (launchersToUnfold.length > 0) {
        const unfoldPages = await Promise.all(
          launchersToUnfold.map((launcherKey) =>
            queryPagedCardsFromRust(
              store.query,
              { archived: false, launcherKey },
              null,
              SNOOZED_LAUNCHER_ACTIVE_CHILDREN_CAP,
            ),
          ),
        );
        const unfoldExtra: Array<RustShellCardRecord> = [];
        for (const page of unfoldPages) {
          for (const child of page.cards) {
            const flags = effectiveRustPriorityFlags(child);
            if ((flags & ACTIVE_CHILD_UNFOLD_MASK) === 0 && !child.needsYou && !child.running) {
              continue;
            }
            const k = `${child.machineId}\0${child.threadId}`;
            if (!seen.has(k)) {
              seen.add(k);
              unfoldExtra.push(child);
            }
          }
        }
        if (unfoldExtra.length > 0) {
          cards = [...cards, ...unfoldExtra];
          ordered = false;
        }
      }
    }
  }

  // On cursor continuation browse pages (`cursor != null`), exclude priority rows already
  // rescued on Page 1 ONLY when `shellSummary()` confirms they fit within Page 1's 512 cap
  // (deduplicates normal browse pages while never dropping priority rows #513+).
  if (!scopeDisjoint && isBrowseMode && input.cursor != null && summary !== null) {
    const allRootsFitCap = summary.totalRoots !== undefined && summary.totalRoots <= 512;
    const excludeNeedsYou = summary.totalNeedsYou <= 512;
    const excludeRunning = summary.totalRunning <= 512;
    if (allRootsFitCap) {
      cards = cards.filter(
        (card) => (effectiveRustPriorityFlags(card) & RUST_PRIORITY_RESCUE_MASK) === 0,
      );
    } else if (excludeNeedsYou || excludeRunning) {
      cards = cards.filter(
        (card) => !(excludeNeedsYou && card.needsYou) && !(excludeRunning && card.running),
      );
    }
  }

  const pageThreads: Array<EnvironmentThreadShell> = [];
  const seenShellKeys = new Set<string>();
  for (const card of cards) {
    const key = resolveRustCardShellKey(card);
    if (seenShellKeys.has(key)) continue;
    const shell = input.threadByKey.get(key) ?? input.decodeColdCard?.(card) ?? null;
    if (shell !== null) {
      seenShellKeys.add(key);
      pageThreads.push(shell);
    }
  }

  return {
    pageThreads,
    cards,
    nextCursor,
    hasMore,
    scopeFiltered: true,
    searchFiltered: trimmedSearch.length > 0,
    ordered,
    summary,
    launcherRollup,
  };
}
