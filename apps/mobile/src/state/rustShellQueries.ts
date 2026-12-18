/**
 * Pure Rust `CardIndexes` / `goat2-client-cache` UI query & summary helpers for mobile thread lists
 * and fleet machine counts.
 *
 * Translates mobile UI machine/project scopes into Rust's injective `(environmentId, nodeId)` tuple
 * keys, runs O(page) indexed `query_cards` / FTS5 search and O(machines) `shell_summary` queries,
 * and resolves returned page records in O(page) without scanning full JS thread arrays.
 */

import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "@goat2/client";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId, ProjectId } from "@goat2/contracts";

import { parseRemoteMachineKey, remoteMachineKey } from "../lib/fleetMachineKey";
import {
  RUST_SHELL_DEFAULT_PAGE_LIMIT,
  type ActiveRustShellStore,
  type RustCardQueryCursor,
  type RustCardQueryFilter,
  type RustMachineCardSummary,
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
  /** Next pagination cursor when `hasMore` is true. */
  readonly nextCursor: RustCardQueryCursor | null;
  readonly hasMore: boolean;
  /** True when Rust already filtered by machine/project/archived scope. */
  readonly scopeFiltered: boolean;
  /** True when Rust FTS5 / title index already applied `searchQuery`. */
  readonly searchFiltered: boolean;
  /** True when `pageThreads` are already ordered by Rust `(updatedAtMs DESC, threadId ASC)`. */
  readonly ordered: boolean;
}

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

/**
 * Parses an injective Rust `machineId` tuple (`JSON.stringify([environmentId, nodeId])`).
 * Returns null for plain non-tuple machine IDs.
 */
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

/**
 * Maps a UI machine selector (`envId` or `goat2-fleet-remote:<env>:<node>`) to the injective
 * Rust `shell_cards.machine_id` tuple key.
 */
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
 * Maps a `RustShellCardRecord` primary key `(machineId, threadId)` to the mobile UI
 * `EnvironmentThreadShell` lookup key (`${environmentId}:${threadId}`).
 */
export function resolveRustCardShellKey(
  card: Pick<RustShellCardRecord, "machineId" | "threadId">,
): string {
  const parsed = parseRustShellScopedMachineId(card.machineId);
  if (parsed === null) {
    return `${card.machineId}:${card.threadId}`;
  }
  if (parsed.environmentId === parsed.nodeId || card.threadId.startsWith("goat2-remote:")) {
    return `${parsed.environmentId}:${card.threadId}`;
  }
  return `${parsed.environmentId}:${encodeRemoteMachineThreadId(parsed.nodeId, card.threadId)}`;
}

/**
 * Projects a single UI project filter ref into Rust `machineId` + raw `projectId` index predicates.
 */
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

/**
 * Projects a Rust `shell_summary` (O(machines)) into a Map keyed by mobile UI machine keys.
 */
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
 * scanning per-thread arrays. Live machines and host-counted/switched-off machines keep their live
 * authoritative counts.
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

/**
 * Builds the `RustCardQueryFilter` for a mobile thread list view (machine, single-project, search).
 * Multi-project views leave `projectId` unset or fan out per project ref in `queryRustShellThreadPage`.
 */
export function buildRustThreadListFilter(input: {
  readonly environmentId: EnvironmentId | null;
  readonly projectRefs?: ReadonlyArray<RustShellProjectScopeRef> | null;
  readonly searchQuery: string;
  readonly needsYou?: boolean | null;
  readonly running?: boolean | null;
  /** Optional raw `machineId` override when querying un-tupled machine keys directly. */
  readonly rawMachineId?: string | null;
}): RustCardQueryFilter {
  const trimmedSearch = input.searchQuery.trim();
  const singleProject =
    input.projectRefs != null && input.projectRefs.length === 1
      ? resolveRustProjectFilter(input.projectRefs[0]!)
      : null;
  const machineId =
    input.rawMachineId !== undefined
      ? input.rawMachineId
      : (resolveRustShellMachineId(input.environmentId) ?? singleProject?.machineId ?? null);
  return {
    archived: false,
    ...(machineId !== null ? { machineId } : {}),
    ...(singleProject !== null ? { projectId: singleProject.projectId } : {}),
    ...(trimmedSearch.length > 0 ? { searchQuery: trimmedSearch } : {}),
    ...(input.needsYou != null ? { needsYou: input.needsYou } : {}),
    ...(input.running != null ? { running: input.running } : {}),
  };
}

/**
 * Queries a cursor-paged slice of thread cards directly from Rust `CardIndexes` / `query_cards`
 * (using B-tree indexes + FTS5 trigram search) and resolves each returned card to its
 * `EnvironmentThreadShell` via O(1) map lookup (`O(page)` total JS work, zero O(N) scans).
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
    /** Optional resolver for cold cards present in Rust SQLite before JS shell hydration. */
    readonly decodeColdCard?: (card: RustShellCardRecord) => EnvironmentThreadShell | null;
  },
): Promise<RustThreadListQueryPage> {
  const limit = input.limit ?? RUST_SHELL_DEFAULT_PAGE_LIMIT;
  const trimmedSearch = input.searchQuery.trim();
  const projectRefs = input.projectRefs ?? null;

  let cards: ReadonlyArray<RustShellCardRecord>;
  let nextCursor: RustCardQueryCursor | null = null;
  let hasMore = false;
  let ordered = true;

  if (projectRefs !== null && projectRefs.length > 1) {
    // Multi-project group: query each scoped (machineId, projectId) in parallel via B-tree index.
    const machineOverride =
      input.rawMachineId !== undefined
        ? input.rawMachineId
        : resolveRustShellMachineId(input.environmentId);
    const pages = await Promise.all(
      projectRefs.map((ref) => {
        const scoped = resolveRustProjectFilter(ref);
        if (machineOverride !== null && scoped.machineId !== machineOverride) {
          return Promise.resolve({ cards: [] as ReadonlyArray<RustShellCardRecord>, hasMore: false, nextCursor: null });
        }
        return store.query.queryCards(
          {
            archived: false,
            machineId: scoped.machineId,
            projectId: scoped.projectId,
            ...(trimmedSearch.length > 0 ? { searchQuery: trimmedSearch } : {}),
            ...(input.needsYou != null ? { needsYou: input.needsYou } : {}),
            ...(input.running != null ? { running: input.running } : {}),
          },
          null,
          limit,
        );
      }),
    );
    const deduped = new Map<string, RustShellCardRecord>();
    for (const page of pages) {
      if (page.hasMore) hasMore = true;
      for (const card of page.cards) {
        deduped.set(`${card.machineId}\0${card.threadId}`, card);
      }
    }
    const merged = [...deduped.values()].sort((a, b) => {
      if (a.updatedAtMs !== b.updatedAtMs) return b.updatedAtMs - a.updatedAtMs;
      if (a.threadId !== b.threadId) return a.threadId < b.threadId ? -1 : 1;
      return a.machineId < b.machineId ? -1 : a.machineId > b.machineId ? 1 : 0;
    });
    if (merged.length > limit) hasMore = true;
    cards = merged.slice(0, limit);
    ordered = true;
  } else {
    const filter = buildRustThreadListFilter(input);
    const page = await store.query.queryCards(filter, input.cursor ?? null, limit);
    cards = page.cards;
    nextCursor = page.nextCursor ?? null;
    hasMore = page.hasMore;
  }

  // In non-search project views, active work (needsYou / running) across the machine stays visible.
  if (
    projectRefs !== null &&
    projectRefs.length > 0 &&
    trimmedSearch.length === 0 &&
    input.cursor == null &&
    input.needsYou == null &&
    input.running == null
  ) {
    const machineFilter =
      input.rawMachineId !== undefined
        ? input.rawMachineId
        : resolveRustShellMachineId(input.environmentId);
    const [needsYouPage, runningPage] = await Promise.all([
      store.query.queryCards(
        { archived: false, ...(machineFilter !== null ? { machineId: machineFilter } : {}), needsYou: true },
        null,
        RUST_SHELL_DEFAULT_PAGE_LIMIT,
      ),
      store.query.queryCards(
        { archived: false, ...(machineFilter !== null ? { machineId: machineFilter } : {}), running: true },
        null,
        RUST_SHELL_DEFAULT_PAGE_LIMIT,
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
