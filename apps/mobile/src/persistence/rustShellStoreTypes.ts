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
}

export interface RustCardQueryCursor {
  readonly updatedAtMs: number;
  readonly threadId: string;
  readonly machineId: string;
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
  readonly latestUpdatedAtMs: number;
}

export interface RustShellSummary {
  readonly totalCards: number;
  readonly archivedCards: number;
  readonly totalRunning: number;
  readonly totalNeedsYou: number;
  readonly machines: ReadonlyArray<RustMachineCardSummary>;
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

export function compareRustShellCards(a: RustShellCardRecord, b: RustShellCardRecord): number {
  if (a.updatedAtMs !== b.updatedAtMs) return b.updatedAtMs - a.updatedAtMs;
  if (a.threadId !== b.threadId) return a.threadId < b.threadId ? -1 : 1;
  if (a.machineId !== b.machineId) return a.machineId < b.machineId ? -1 : 1;
  return 0;
}

function isAfterCursor(card: RustShellCardRecord, cursor: RustCardQueryCursor): boolean {
  if (card.updatedAtMs < cursor.updatedAtMs) return true;
  if (card.updatedAtMs > cursor.updatedAtMs) return false;
  if (card.threadId > cursor.threadId) return true;
  if (card.threadId < cursor.threadId) return false;
  return card.machineId > cursor.machineId;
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

  const allMatched: Array<RustShellCardRecord> = [];
  for (const card of cards) {
    if (filter.machineId != null && card.machineId !== filter.machineId) continue;
    if (filter.projectId != null && card.projectId !== filter.projectId) continue;
    if (filter.parentThreadId != null && (card.parentThreadId ?? null) !== filter.parentThreadId) {
      continue;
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
  allMatched.sort(compareRustShellCards);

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

  const matched = cursor === null ? allMatched : allMatched.filter((card) => isAfterCursor(card, cursor));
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
    { total: number; archived: number; running: number; needsYou: number; latest: number }
  >();
  for (const card of cards) {
    let entry = byMachine.get(card.machineId);
    if (entry === undefined) {
      entry = { total: 0, archived: 0, running: 0, needsYou: 0, latest: card.updatedAtMs };
      byMachine.set(card.machineId, entry);
    } else if (card.updatedAtMs > entry.latest) {
      entry.latest = card.updatedAtMs;
    }
    if (card.archived) {
      entry.archived += 1;
    } else {
      entry.total += 1;
      if (card.running) entry.running += 1;
      if (card.needsYou) entry.needsYou += 1;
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
      latestUpdatedAtMs: m.latest,
    }));
  let totalCards = 0;
  let archivedCards = 0;
  let totalRunning = 0;
  let totalNeedsYou = 0;
  for (const m of machines) {
    totalCards += m.totalCards;
    archivedCards += m.archivedCards;
    totalRunning += m.runningCards;
    totalNeedsYou += m.needsYouCards;
  }
  return { totalCards, archivedCards, totalRunning, totalNeedsYou, machines };
}
