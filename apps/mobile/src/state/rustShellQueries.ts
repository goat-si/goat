/**
 * Pure Rust `CardIndexes` / `goat2-client-cache` UI query, live incremental index sync, and
 * O(machines) summary helpers for mobile thread lists and fleet machine counts.
 *
 * Zero React Native or Effect runtime imports so isolated Vite+ hook suites stay fast and clean.
 */

import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "@goat2/client";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId, ProjectId } from "@goat2/contracts";

import { parseRemoteMachineKey, remoteMachineKey } from "../lib/fleetMachineKey";
import {
  RUST_SHELL_DEFAULT_PAGE_LIMIT,
  RUST_SHELL_MAX_CARDS_PER_TX,
  RUST_SHELL_MAX_PAGE_LIMIT,
  type ActiveRustShellStore,
  type RustCardQueryCursor,
  type RustCardQueryFilter,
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
}

export const EMPTY_RUST_THREAD_LIST_PAGE: RustThreadListQueryPage = Object.freeze({
  pageThreads: Object.freeze([]),
  cards: Object.freeze([]),
  nextCursor: null,
  hasMore: false,
  scopeFiltered: true,
  searchFiltered: false,
  ordered: true,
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

const projectedRecordCache = new WeakMap<EnvironmentThreadShell, RustShellCardRecord>();

/** Projects a live `EnvironmentThreadShell` into a `RustShellCardRecord` (cached by shell reference). */
export function projectLiveShellToRustCard(shell: EnvironmentThreadShell): RustShellCardRecord {
  const cached = projectedRecordCache.get(shell);
  if (cached !== undefined) return cached;
  const envId = String(shell.environmentId);
  const remoteId = decodeRemoteMachineThreadId(String(shell.id));
  const nodeId = shell.source?.remoteMachine?.nodeId ?? remoteId?.nodeId ?? envId;
  const rawThreadId = remoteId ? remoteId.threadId : String(shell.id);
  const remoteProject = decodeRemoteMachineThreadId(String(shell.projectId));
  const canonicalProjectId = remoteProject ? remoteProject.threadId : String(shell.projectId);
  const archived = shell.archivedAt !== null;
  const running =
    !archived &&
    (shell.latestRun?.status === "running" ||
      shell.runtime?.status === "running" ||
      (shell.pendingBackgroundTasks?.length ?? 0) > 0);
  const needsYou =
    !archived &&
    (shell.hasPendingApprovals ||
      shell.hasPendingUserInput ||
      shell.pendingSubagentRequest != null);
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
    title: shell.title ?? "",
    status: running ? "running" : needsYou ? "waiting" : "idle",
    running,
    needsYou,
    archived,
    updatedAtMs,
    cardSeq: 0,
  };
  projectedRecordCache.set(shell, record);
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
      if (st.tracked.get(k) === shell && st.keys.has(k)) {
        nextKeys.set(k, st.keys.get(k)!);
        continue;
      }
      const record = projectLiveShellToRustCard(shell);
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

  let cards: ReadonlyArray<RustShellCardRecord> = [];
  let nextCursor: RustCardQueryCursor | null = null;
  let hasMore = false;
  let ordered = true;
  let scopeDisjoint = false;

  if (projectRefs !== null && projectRefs.length > 1) {
    const machineOverride =
      input.rawMachineId !== undefined
        ? input.rawMachineId
        : resolveRustShellMachineId(input.environmentId);
    const matchingRefs = projectRefs
      .map((ref) => resolveRustProjectFilter(ref))
      .filter((scoped) => machineOverride === null || scoped.machineId === machineOverride);
    if (matchingRefs.length === 0) {
      scopeDisjoint = true;
    } else {
      const pages = await Promise.all(
        matchingRefs.map((scoped) =>
          queryPagedCardsFromRust(
            store.query,
            {
              archived: false,
              machineId: scoped.machineId,
              projectId: scoped.projectId,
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
    }
  } else {
    const filter = buildRustThreadListFilter(input);
    if (filter === null) {
      scopeDisjoint = true;
    } else {
      const page = await queryPagedCardsFromRust(
        store.query,
        filter,
        input.cursor ?? null,
        limit,
      );
      cards = page.cards;
      nextCursor = page.nextCursor;
      hasMore = page.hasMore;
    }
  }

  // In non-disjoint non-search browse views, active priority work (`needsYou` / `running`) stays
  // visible via Rust's partial indexes so older priority rows are never hidden behind newer idle
  // rows. Disjoint machine+project intersections must return strictly empty (zero active leakage).
  if (
    !scopeDisjoint &&
    trimmedSearch.length === 0 &&
    input.cursor == null &&
    input.needsYou == null &&
    input.running == null
  ) {
    const singleProjectFilter =
      projectRefs !== null && projectRefs.length === 1
        ? resolveRustProjectFilter(projectRefs[0]!)
        : null;
    const machineFilter =
      input.rawMachineId !== undefined
        ? input.rawMachineId
        : resolveRustShellMachineId(input.environmentId) ?? singleProjectFilter?.machineId ?? null;
    const [needsYouPage, runningPage] = await Promise.all([
      queryPagedCardsFromRust(
        store.query,
        { archived: false, ...(machineFilter !== null ? { machineId: machineFilter } : {}), needsYou: true },
        null,
        512,
      ),
      queryPagedCardsFromRust(
        store.query,
        { archived: false, ...(machineFilter !== null ? { machineId: machineFilter } : {}), running: true },
        null,
        512,
      ),
    ]);
    if (needsYouPage.cards.length > 0 || runningPage.cards.length > 0) {
      const seen = new Set(cards.map((c) => `${c.machineId}\0${c.threadId}`));
      const extra: Array<RustShellCardRecord> = [];
      for (const c of [...needsYouPage.cards, ...runningPage.cards]) {
        const k = `${c.machineId}\0${c.threadId}`;
        if (!seen.has(k)) {
          seen.add(k);
          extra.push(c);
        }
      }
      if (extra.length > 0) {
        cards = [...cards, ...extra];
        ordered = false;
      }
    }
  }

  // On cursor continuation browse pages (`cursor != null`), exclude `needsYou`/`running` rows
  // ONLY when O(machines) `shellSummary()` confirms all active rows fit within page 1's 512 cap
  // (deduplicates normal browse pages while never dropping priority rows #513+).
  if (
    !scopeDisjoint &&
    trimmedSearch.length === 0 &&
    input.cursor != null &&
    input.needsYou == null &&
    input.running == null
  ) {
    const summary = await store.query.shellSummary();
    const excludeNeedsYou = summary.totalNeedsYou <= 512;
    const excludeRunning = summary.totalRunning <= 512;
    if (excludeNeedsYou || excludeRunning) {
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
  };
}
