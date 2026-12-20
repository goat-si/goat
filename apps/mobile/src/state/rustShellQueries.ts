/**
 * Pure Rust `CardIndexes` / `goat2-client-cache` UI query, live incremental index sync, and
 * O(machines) summary helpers for mobile thread lists and fleet machine counts.
 *
 * Zero React Native or Effect runtime imports so isolated Vite+ hook suites stay fast and clean.
 */

import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "@goat2/client";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId } from "@goat2/contracts";

import {
  RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE,
  RUST_PRIORITY_FLAG_NEEDS_YOU,
  RUST_PRIORITY_FLAG_PROVIDER_WAIT,
  RUST_PRIORITY_FLAG_RUNNING,
  RUST_PRIORITY_FLAG_UNREAD,
  RUST_PRIORITY_FLAG_WOKE,
  RUST_PRIORITY_RESCUE_MASK,
  RUST_SHELL_DEFAULT_PAGE_LIMIT,
  RUST_SHELL_MAX_PAGE_LIMIT,
  effectiveRustPriorityFlags,
  isRustCardRoot,
  type ActiveRustShellStore,
  type RustCardQueryCursor,
  type RustCardQueryFilter,
  type RustLauncherCardSummary,
  type RustShellCardKey,
  type RustShellCardRecord,
  type RustShellSummary,
} from "../persistence/rustShellStore";
import { rustShellScopedMachineId } from "../persistence/shell-cold-index";
import {
  canonicalThreadLookupKey,
  EMPTY_RUST_THREAD_LIST_PAGE,
  parseRustShellScopedMachineId,
  resolveRustCardShellKey,
  resolveRustProjectFilter,
  resolveRustShellMachineId,
  resolveUiMachineKeyFromRustMachineId,
  type RustShellProjectScopeRef,
  type RustThreadListQueryPage,
} from "./rustShellQuerySummary";
import { projectLiveShellToRustCard } from "./rustShellLiveSync";

export {
  applyRustShellMachineCountsToSummaries,
  buildThreadByKeyMap,
  canonicalThreadLookupKey,
  EMPTY_RUST_MACHINE_COUNTS,
  EMPTY_RUST_THREAD_LIST_PAGE,
  getLaunchChildrenByLauncherKey,
  mapRustSummaryToMachineCounts,
  parseRustShellScopedMachineId,
  resolveRustCardShellKey,
  resolveRustProjectFilter,
  resolveRustShellMachineId,
  resolveUiMachineKeyFromRustMachineId,
  summarizeRustShellMachines,
  type RustShellMachineCountsSummary,
  type RustShellProjectScopeRef,
  type RustThreadListQueryPage,
} from "./rustShellQuerySummary";
export {
  computeShellLauncherKey,
  projectLiveShellToRustCard,
  syncLiveShellThreadsToRustIndex,
} from "./rustShellLiveSync";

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
