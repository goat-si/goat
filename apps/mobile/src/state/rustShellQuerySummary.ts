/**
 * Pure Rust shell index key mapping, lookup caches, and O(machines) summary helpers.
 */

import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "@goat2/client";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId, ProjectId } from "@goat2/contracts";

import { parseRemoteMachineKey, remoteMachineKey } from "../lib/fleetMachineKey";
import type {
  ActiveRustShellStore,
  RustCardQueryCursor,
  RustLauncherCardSummary,
  RustMachineCardSummary,
  RustShellCardRecord,
  RustShellSummary,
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
