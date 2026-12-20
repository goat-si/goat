/**
 * Shared types, capability guard, native loader, and deterministic JS fallbacks for the unified
 * Rust shell store (`rustShellStore.ts`). Hermes-safe.
 */

export const RUST_SHELL_DEFAULT_PAGE_LIMIT = 50;
export const RUST_SHELL_MAX_PAGE_LIMIT = 256;
export const RUST_SHELL_MAX_CARDS_PER_TX = 512;
export const RUST_SHELL_MAX_KV_OPS_PER_TX = 500;
export const RUST_SHELL_MAX_KV_BATCH_BYTES = 4 * 1024 * 1024;
export const RUST_SHELL_ENV_KEYS_PREFIX = "goat2:shell-env-keys:";
export const RUST_SHELL_LEGACY_MIGRATION_SENTINEL_KEY = "goat2:legacy-hot-shell-migrated:v1";
export const RUST_SHELL_LEGACY_STAGING_KEY = "goat2:legacy-hot-shell-staging:v1";
export const LEGACY_DB_MIGRATED_MARKER_KEY = "goat2:legacy-migrated-to-rust:v1";

/** Priority flag bitmask constants shared with Rust `goat2-client-cache` (schema v3+). */
export const RUST_PRIORITY_FLAG_NEEDS_YOU = 1 << 0;
export const RUST_PRIORITY_FLAG_RUNNING = 1 << 1;
export const RUST_PRIORITY_FLAG_UNREAD = 1 << 2;
export const RUST_PRIORITY_FLAG_PINNED = 1 << 3;
export const RUST_PRIORITY_FLAG_ACTIVE_OVERRIDE = 1 << 4;
export const RUST_PRIORITY_FLAG_PROVIDER_WAIT = 1 << 5;
export const RUST_PRIORITY_FLAG_WOKE = 1 << 6;
export const RUST_PRIORITY_FLAG_REMOTE_DELEGATED = 1 << 7;
export const RUST_PRIORITY_RESCUE_MASK = 0x7f;

/** Disposable cache KV prefixes cleared by global cache clears. */
export const DISPOSABLE_CACHE_KV_PREFIXES: ReadonlyArray<string> = [
  "goat2:shell-",
  "goat2:thread-",
  "goat2:conversation-cache-",
];

/** Disposable exact KV keys cleared by global cache clears. */
export const DISPOSABLE_CACHE_KV_KEYS: ReadonlyArray<string> = ["hot-shell:v1"];

/** Authoritative durable KV prefixes that must never be deleted by cache clears or evicted from L0. */
export const DURABLE_USER_KV_PREFIXES: ReadonlyArray<string> = ["resume-retired:"];

/** Authoritative durable exact KV keys that must never be deleted by cache clears or evicted from L0. */
export const DURABLE_USER_KV_KEYS: ReadonlyArray<string> = [
  "goat.catalog.metadata.v2",
  "goat.mobile.pen_transport.v1",
  "goat.mobile.pen_services.v1",
  RUST_SHELL_LEGACY_MIGRATION_SENTINEL_KEY,
];

const DURABLE_USER_KV_KEY_SET = new Set<string>(DURABLE_USER_KV_KEYS);
const DISPOSABLE_CACHE_KV_KEY_SET = new Set<string>(DISPOSABLE_CACHE_KV_KEYS);

/** Returns true for durable user metadata, crash-latches, retirement markers, and migration sentinel. */
export function isDurableUserKvKey(key: string): boolean {
  if (DURABLE_USER_KV_KEY_SET.has(key)) return true;
  return DURABLE_USER_KV_PREFIXES.some((prefix) => key.startsWith(prefix));
}

/** Returns true for disposable cache keys (shell/thread cursors, baselines, hot-shell snapshot). */
export function isDisposableCacheKvKey(key: string): boolean {
  if (isDurableUserKvKey(key)) return false;
  if (DISPOSABLE_CACHE_KV_KEY_SET.has(key)) return true;
  return DISPOSABLE_CACHE_KV_PREFIXES.some((prefix) => key.startsWith(prefix));
}

export interface RustShellKvEntry {
  readonly key: string;
  readonly value: string;
  readonly version: number;
  readonly updatedAtMs: number;
  readonly expiresAtMs?: number | null;
}

export interface RustShellCardKey {
  readonly machineId: string;
  readonly threadId: string;
}

export interface RustShellCardRecord {
  readonly machineId: string;
  readonly threadId: string;
  readonly projectId: string;
  readonly parentThreadId?: string | null;
  readonly launcherKey?: string | null;
  readonly isRoot?: boolean;
  readonly priorityFlags?: number;
  readonly title: string;
  readonly status: string;
  readonly running: boolean;
  readonly needsYou: boolean;
  readonly archived: boolean;
  readonly updatedAtMs: number;
  readonly cardSeq: number;
  readonly payload?: string;
}

export interface RustCardQueryFilter {
  readonly machineId?: string | null;
  readonly projectId?: string | null;
  readonly parentThreadId?: string | null;
  readonly needsYou?: boolean | null;
  readonly running?: boolean | null;
  readonly searchQuery?: string | null;
  readonly archived?: boolean | null;
  readonly rootOnly?: boolean | null;
  readonly priorityOnly?: boolean | null;
  readonly launcherKey?: string | null;
}

export interface RustCardQueryCursor {
  readonly updatedAtMs: number;
  readonly threadId: string;
  readonly machineId: string;
  readonly sortRank?: number | null;
}

export interface RustShellCardsPage {
  readonly cards: ReadonlyArray<RustShellCardRecord>;
  readonly nextCursor?: RustCardQueryCursor | null;
  readonly hasMore: boolean;
}

export interface RustMachineCardSummary {
  readonly machineId: string;
  readonly totalCards: number;
  readonly archivedCards: number;
  readonly runningCards: number;
  readonly needsYouCards: number;
  readonly rootCards?: number;
  readonly latestUpdatedAtMs: number;
}

export interface RustLauncherCardSummary {
  readonly launcherKey: string;
  readonly totalCards: number;
  readonly runningCards: number;
  readonly needsYouCards: number;
  readonly unreadCards: number;
  readonly liftRunningCards: number;
  readonly latestUpdatedAtMs: number;
  /** Subtree lift urgency propagated from nested descendants (kept separate from direct-child badge counts). */
  readonly liftedAttention?: boolean;
  readonly liftedWorking?: boolean;
  readonly liftedUnseen?: boolean;
}

export interface RustProjectRootSummary {
  readonly machineId: string;
  readonly projectId: string;
  readonly rootCards: number;
}

export interface RustShellSummary {
  readonly totalCards: number;
  readonly archivedCards: number;
  readonly totalRunning: number;
  readonly totalNeedsYou: number;
  readonly totalRoots?: number;
  readonly machines: ReadonlyArray<RustMachineCardSummary>;
  readonly launchers?: ReadonlyArray<RustLauncherCardSummary>;
  readonly projects?: ReadonlyArray<RustProjectRootSummary>;
}

export type RustShellSaveOutcome =
  | { readonly status: "saved" }
  | { readonly status: "deferred"; readonly reason: string };

export interface RustShellTrimReport {
  readonly ran: boolean;
  readonly closedReaders: number;
  readonly vacuumedPages: number;
  readonly walBytesBefore: number;
  readonly walBytesAfter: number;
}

export class RustShellDeferredError extends Error {
  readonly reason: string;

  constructor(reason: string) {
    super(`Rust shell store write deferred: ${reason}`);
    this.name = "RustShellDeferredError";
    this.reason = reason;
  }
}

export interface RustShellNativeStatus {
  readonly phase?: string;
  readonly generation?: number;
  readonly openConnections?: number;
  readonly activeTransactions?: number;
}

/** Native Expo module contract exposed by `GoatConversationCacheModule.{swift,kt}`. */
export interface RustShellStoreNative {
  readonly start: () => Promise<unknown>;
  readonly status?: () => Promise<RustShellNativeStatus | null>;
  readonly getKv: (key: string, nowMs?: number | null) => Promise<RustShellKvEntry | null>;
  readonly getKvBatch: (
    keys: ReadonlyArray<string>,
    nowMs?: number | null,
  ) => Promise<ReadonlyArray<RustShellKvEntry>>;
  readonly listKvPrefix: (
    prefix: string,
    afterKey?: string | null,
    nowMs?: number | null,
    limit?: number,
  ) => Promise<ReadonlyArray<RustShellKvEntry>>;
  readonly putKv: (
    key: string,
    value: string,
    version: number,
    updatedAtMs: number,
    expiresAtMs: number | null,
    essential: boolean,
  ) => Promise<RustShellSaveOutcome>;
  readonly deleteKv: (key: string, essential: boolean) => Promise<RustShellSaveOutcome>;
  readonly pruneExpiredKv: (nowMs: number, essential: boolean) => Promise<RustShellSaveOutcome>;
  readonly clearKvPrefix: (prefix: string, essential: boolean) => Promise<RustShellSaveOutcome>;
  readonly clearAllKv: (essential: boolean) => Promise<RustShellSaveOutcome>;
  readonly upsertShellCards: (
    cards: ReadonlyArray<RustShellCardRecord>,
    essential: boolean,
  ) => Promise<RustShellSaveOutcome>;
  readonly deleteShellCards: (
    keys: ReadonlyArray<RustShellCardKey>,
    essential: boolean,
  ) => Promise<RustShellSaveOutcome>;
  readonly syncShellDelta: (
    upserts: ReadonlyArray<RustShellCardRecord>,
    deletes: ReadonlyArray<RustShellCardKey>,
    kvPuts: ReadonlyArray<RustShellKvEntry>,
    kvDeletes: ReadonlyArray<string>,
    essential: boolean,
  ) => Promise<RustShellSaveOutcome>;
  readonly clearShellMachine: (
    machineId: string,
    essential: boolean,
  ) => Promise<RustShellSaveOutcome>;
  readonly clearAllShellCards: (essential: boolean) => Promise<RustShellSaveOutcome>;
  readonly queryShellCards: (
    filter: RustCardQueryFilter,
    cursor: RustCardQueryCursor | null,
    limit: number,
  ) => Promise<RustShellCardsPage>;
  readonly getShellCards?: (
    keys: ReadonlyArray<RustShellCardKey>,
  ) => Promise<ReadonlyArray<RustShellCardRecord>>;
  readonly shellSummary: () => Promise<RustShellSummary>;
  readonly trimMemory: () => Promise<RustShellTrimReport>;
}

const NATIVE_MODULE_NAME = "GoatConversationCache";

export function isRustShellStoreNative(candidate: unknown): candidate is RustShellStoreNative {
  if (typeof candidate !== "object" || candidate === null) return false;
  const mod = candidate as Partial<RustShellStoreNative>;
  return (
    typeof mod.start === "function" &&
    typeof mod.getKv === "function" &&
    typeof mod.getKvBatch === "function" &&
    typeof mod.listKvPrefix === "function" &&
    typeof mod.putKv === "function" &&
    typeof mod.deleteKv === "function" &&
    typeof mod.pruneExpiredKv === "function" &&
    typeof mod.clearKvPrefix === "function" &&
    typeof mod.clearAllKv === "function" &&
    typeof mod.upsertShellCards === "function" &&
    typeof mod.deleteShellCards === "function" &&
    typeof mod.syncShellDelta === "function" &&
    typeof mod.clearShellMachine === "function" &&
    typeof mod.clearAllShellCards === "function" &&
    typeof mod.queryShellCards === "function" &&
    typeof mod.shellSummary === "function" &&
    typeof mod.trimMemory === "function"
  );
}

/** Resolves the native Rust shell store module lazily (returns null when unlinked or on web/Node). */
export async function resolveRustShellStoreNative(): Promise<RustShellStoreNative | null> {
  try {
    const { loadExpo } = await import("../native/lazyNativeModules");
    const { requireOptionalNativeModule } = await loadExpo();
    const candidate = requireOptionalNativeModule<unknown>(NATIVE_MODULE_NAME);
    return isRustShellStoreNative(candidate) ? candidate : null;
  } catch {
    return null;
  }
}

export function effectiveRustPriorityFlags(card: RustShellCardRecord): number {
  if (card.archived) return 0;
  return (
    (card.priorityFlags ?? 0) |
    (card.needsYou ? RUST_PRIORITY_FLAG_NEEDS_YOU : 0) |
    (card.running ? RUST_PRIORITY_FLAG_RUNNING : 0)
  );
}

export function isRustCardRoot(card: RustShellCardRecord): boolean {
  if (card.isRoot !== undefined) return card.isRoot;
  return card.launcherKey == null || card.launcherKey.length === 0;
}

/** Active-first sort rank for launcher child pagination: needsYou(0) < running/wait(1) < unread/woke(2) < quiet(3). Mirrors Rust `card_child_sort_rank`. */
export function rustLauncherChildSortRank(card: RustShellCardRecord): number {
  const flags = effectiveRustPriorityFlags(card);
  if ((flags & RUST_PRIORITY_FLAG_NEEDS_YOU) !== 0) return 0;
  if ((flags & (RUST_PRIORITY_FLAG_RUNNING | RUST_PRIORITY_FLAG_PROVIDER_WAIT)) !== 0) return 1;
  if ((flags & (RUST_PRIORITY_FLAG_UNREAD | RUST_PRIORITY_FLAG_WOKE)) !== 0) return 2;
  return 3;
}

export function compareRustShellCards(a: RustShellCardRecord, b: RustShellCardRecord): number {
  if (a.updatedAtMs !== b.updatedAtMs) return b.updatedAtMs - a.updatedAtMs;
  if (a.threadId !== b.threadId) return a.threadId < b.threadId ? -1 : 1;
  if (a.machineId !== b.machineId) return a.machineId < b.machineId ? -1 : 1;
  return 0;
}

function compareRustLauncherChildCards(a: RustShellCardRecord, b: RustShellCardRecord): number {
  const rankDiff = rustLauncherChildSortRank(a) - rustLauncherChildSortRank(b);
  if (rankDiff !== 0) return rankDiff;
  return compareRustShellCards(a, b);
}

function isAfterCursor(card: RustShellCardRecord, cursor: RustCardQueryCursor): boolean {
  if (card.updatedAtMs < cursor.updatedAtMs) return true;
  if (card.updatedAtMs > cursor.updatedAtMs) return false;
  if (card.threadId > cursor.threadId) return true;
  if (card.threadId < cursor.threadId) return false;
  return card.machineId > cursor.machineId;
}

function isAfterLauncherCursor(card: RustShellCardRecord, cursor: RustCardQueryCursor): boolean {
  const cardRank = rustLauncherChildSortRank(card);
  const cursorRank = cursor.sortRank ?? 0;
  if (cardRank > cursorRank) return true;
  if (cardRank < cursorRank) return false;
  return isAfterCursor(card, cursor);
}

/** Deterministic JS fallback matching Rust `query_cards` semantics when native bindings are absent. */
export function queryCardsInMemoryFallback(
  cards: ReadonlyArray<RustShellCardRecord>,
  filter: RustCardQueryFilter,
  cursor: RustCardQueryCursor | null = null,
  limit = RUST_SHELL_DEFAULT_PAGE_LIMIT,
): RustShellCardsPage {
  const capped = Math.max(1, Math.min(RUST_SHELL_MAX_PAGE_LIMIT, Math.floor(limit)));
  const sanitized = (filter.searchQuery ?? "").replace(/\0/g, "").slice(0, 512);
  const foldedQuery = sanitized.trim().toLowerCase();
  const terms = foldedQuery
    .split(/\s+/)
    .filter((term) => term.length > 0)
    .slice(0, 16);
  const launcherKeyFilter = filter.launcherKey ?? null;

  const allMatched: Array<RustShellCardRecord> = [];
  for (const card of cards) {
    if (filter.machineId != null && card.machineId !== filter.machineId) continue;
    if (filter.projectId != null && card.projectId !== filter.projectId) continue;
    if (filter.parentThreadId != null && (card.parentThreadId ?? null) !== filter.parentThreadId) {
      continue;
    }
    if (launcherKeyFilter !== null && (card.launcherKey ?? null) !== launcherKeyFilter) {
      continue;
    }
    if (filter.rootOnly != null && isRustCardRoot(card) !== filter.rootOnly) continue;
    if (filter.priorityOnly != null) {
      const isPriority = (effectiveRustPriorityFlags(card) & RUST_PRIORITY_RESCUE_MASK) !== 0;
      if (isPriority !== filter.priorityOnly) continue;
    }
    if (filter.needsYou != null && card.needsYou !== filter.needsYou) continue;
    if (filter.running != null && card.running !== filter.running) continue;
    if (filter.archived != null && card.archived !== filter.archived) continue;
    if (terms.length > 0) {
      const folded = card.title.toLowerCase();
      if (!terms.every((term) => folded.includes(term))) continue;
    }
    allMatched.push(card);
  }

  const useLauncherChildOrder = launcherKeyFilter !== null && foldedQuery.length === 0;
  allMatched.sort(useLauncherChildOrder ? compareRustLauncherChildCards : compareRustShellCards);

  if (foldedQuery.length > 0) {
    const exactMatches = allMatched.filter((card) => card.title.toLowerCase() === foldedQuery);
    const nonExact = allMatched.filter((card) => card.title.toLowerCase() !== foldedQuery);
    const cursorCard =
      cursor === null
        ? null
        : (cards.find(
            (card) => card.machineId === cursor.machineId && card.threadId === cursor.threadId,
          ) ?? null);
    const inExactTier = cursor === null || cursorCard?.title.toLowerCase() === foldedQuery;
    if (inExactTier) {
      const exactAfter =
        cursor === null ? exactMatches : exactMatches.filter((card) => isAfterCursor(card, cursor));
      if (exactAfter.length > capped) {
        const pageCards = exactAfter.slice(0, capped);
        const last = pageCards[pageCards.length - 1]!;
        return {
          cards: pageCards,
          nextCursor: {
            updatedAtMs: last.updatedAtMs,
            threadId: last.threadId,
            machineId: last.machineId,
          },
          hasMore: true,
        };
      }
      const remaining = capped - exactAfter.length;
      if (remaining === 0) {
        const hasMore = nonExact.length > 0;
        const last = exactAfter[exactAfter.length - 1];
        return {
          cards: exactAfter,
          nextCursor:
            hasMore && last !== undefined
              ? {
                  updatedAtMs: last.updatedAtMs,
                  threadId: last.threadId,
                  machineId: last.machineId,
                }
              : null,
          hasMore,
        };
      }
      const pageNonExact = nonExact.slice(0, remaining);
      const hasMore = nonExact.length > remaining;
      const combined = [...exactAfter, ...pageNonExact];
      const last = combined[combined.length - 1];
      return {
        cards: combined,
        nextCursor:
          hasMore && last !== undefined
            ? {
                updatedAtMs: last.updatedAtMs,
                threadId: last.threadId,
                machineId: last.machineId,
              }
            : null,
        hasMore,
      };
    }
    const after = nonExact.filter((card) => isAfterCursor(card, cursor));
    const hasMore = after.length > capped;
    const pageCards = hasMore ? after.slice(0, capped) : after;
    const last = pageCards[pageCards.length - 1];
    return {
      cards: pageCards,
      nextCursor:
        hasMore && last !== undefined
          ? {
              updatedAtMs: last.updatedAtMs,
              threadId: last.threadId,
              machineId: last.machineId,
            }
          : null,
      hasMore,
    };
  }

  const matched =
    cursor === null
      ? allMatched
      : allMatched.filter((card) =>
          useLauncherChildOrder ? isAfterLauncherCursor(card, cursor) : isAfterCursor(card, cursor),
        );
  const hasMore = matched.length > capped;
  const pageCards = hasMore ? matched.slice(0, capped) : matched;
  const last = pageCards[pageCards.length - 1];
  return {
    cards: pageCards,
    nextCursor:
      hasMore && last !== undefined
        ? {
            updatedAtMs: last.updatedAtMs,
            threadId: last.threadId,
            machineId: last.machineId,
            ...(useLauncherChildOrder ? { sortRank: rustLauncherChildSortRank(last) } : {}),
          }
        : null,
    hasMore,
  };
}

/** Deterministic JS fallback matching Rust `shell_summary` semantics when native bindings are absent. */
export function summarizeCardsInMemoryFallback(
  cards: ReadonlyArray<RustShellCardRecord>,
): RustShellSummary {
  const byMachine = new Map<
    string,
    {
      total: number;
      archived: number;
      running: number;
      needsYou: number;
      rootCards: number;
      latest: number;
    }
  >();
  const byLauncher = new Map<
    string,
    {
      totalCards: number;
      runningCards: number;
      needsYouCards: number;
      unreadCards: number;
      liftRunningCards: number;
      latestUpdatedAtMs: number;
    }
  >();
  const byProject = new Map<string, { machineId: string; projectId: string; rootCards: number }>();

  for (const card of cards) {
    let entry = byMachine.get(card.machineId);
    if (entry === undefined) {
      entry = { total: 0, archived: 0, running: 0, needsYou: 0, rootCards: 0, latest: card.updatedAtMs };
      byMachine.set(card.machineId, entry);
    } else if (card.updatedAtMs > entry.latest) {
      entry.latest = card.updatedAtMs;
    }
    if (card.archived) {
      entry.archived += 1;
      continue;
    }
    entry.total += 1;
    if (card.running) entry.running += 1;
    if (card.needsYou) entry.needsYou += 1;

    const root = isRustCardRoot(card);
    if (root) {
      entry.rootCards += 1;
      const pk = `${card.machineId}\0${card.projectId}`;
      let proj = byProject.get(pk);
      if (proj === undefined) {
        proj = { machineId: card.machineId, projectId: card.projectId, rootCards: 0 };
        byProject.set(pk, proj);
      }
      proj.rootCards += 1;
    }

    const launcherKey = card.launcherKey;
    if (typeof launcherKey === "string" && launcherKey.length > 0) {
      let l = byLauncher.get(launcherKey);
      if (l === undefined) {
        l = {
          totalCards: 0,
          runningCards: 0,
          needsYouCards: 0,
          unreadCards: 0,
          liftRunningCards: 0,
          latestUpdatedAtMs: card.updatedAtMs,
        };
        byLauncher.set(launcherKey, l);
      } else if (card.updatedAtMs > l.latestUpdatedAtMs) {
        l.latestUpdatedAtMs = card.updatedAtMs;
      }
      const flags = effectiveRustPriorityFlags(card);
      const isNeedsYou = card.needsYou || (flags & RUST_PRIORITY_FLAG_NEEDS_YOU) !== 0;
      const isRunning =
        !isNeedsYou &&
        (card.running || (flags & (RUST_PRIORITY_FLAG_RUNNING | RUST_PRIORITY_FLAG_PROVIDER_WAIT)) !== 0);
      const isRemoteDelegated = (flags & RUST_PRIORITY_FLAG_REMOTE_DELEGATED) !== 0;
      const isUnread =
        !isRemoteDelegated && (flags & (RUST_PRIORITY_FLAG_UNREAD | RUST_PRIORITY_FLAG_WOKE)) !== 0;
      l.totalCards += 1;
      if (isRunning) l.runningCards += 1;
      if (isNeedsYou) l.needsYouCards += 1;
      if (isUnread) l.unreadCards += 1;
      if (isRunning && !isRemoteDelegated) l.liftRunningCards += 1;
    }
  }

  const machines: Array<RustMachineCardSummary> = [...byMachine.entries()]
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([machineId, m]) => ({
      machineId,
      totalCards: m.total,
      archivedCards: m.archived,
      runningCards: m.running,
      needsYouCards: m.needsYou,
      rootCards: m.rootCards,
      latestUpdatedAtMs: m.latest,
    }));
  const launchers: Array<RustLauncherCardSummary> = [...byLauncher.entries()]
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([launcherKey, l]) => ({
      launcherKey,
      ...l,
    }));
  const projects: Array<RustProjectRootSummary> = [...byProject.values()].sort((a, b) => {
    if (a.machineId !== b.machineId) return a.machineId < b.machineId ? -1 : 1;
    if (a.projectId !== b.projectId) return a.projectId < b.projectId ? -1 : 1;
    return 0;
  });

  let totalCards = 0;
  let archivedCards = 0;
  let totalRunning = 0;
  let totalNeedsYou = 0;
  let totalRoots = 0;
  for (const m of machines) {
    totalCards += m.totalCards;
    archivedCards += m.archivedCards;
    totalRunning += m.runningCards;
    totalNeedsYou += m.needsYouCards;
    totalRoots += m.rootCards ?? 0;
  }
  return {
    totalCards,
    archivedCards,
    totalRunning,
    totalNeedsYou,
    totalRoots,
    machines,
    launchers,
    projects,
  };
}
