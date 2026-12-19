import type { EnvironmentId } from "@goat2/contracts";
import { utf8ByteLength as sharedUtf8ByteLength } from "@goat2/client";

import {
  HOT_SHELL_EVICTION_CANDIDATES_SQL,
  THREAD_BASELINE_INDEX_KEY,
  planHotShellEviction,
  type HotShellEvictionCandidate,
} from "./hot-shell-eviction";
import {
  parseThreadBaselineIndex,
  serializeThreadBaselineIndex,
} from "../connection/thread-baseline-retention";

export { planHotShellEviction, type HotShellEvictionCandidate } from "./hot-shell-eviction";

export const HOT_SHELL_SCHEMA_VERSION = 1 as const;
export const HOT_SHELL_MAX_BYTES = 256 * 1024;
export const HOT_SHELL_MAX_MACHINES = 30;
export const HOT_SHELL_MAX_CARDS = 50;
export const HOT_SHELL_DATABASE_NAME = "goat-hot-shell.db";
export const HOT_SHELL_SNAPSHOT_KEY = "hot-shell:v1";
/** WAL bytes SQLite keeps after a checkpoint resets the log. */
export const HOT_SHELL_JOURNAL_SIZE_LIMIT_BYTES = 2 * 1024 * 1024;
/**
 * Key and value bytes of the whole store. Past it a trim evicts cache entries (never preferences,
 * drafts, cursors on their own or revocation records), least recently written first.
 */
export const HOT_SHELL_KV_MAX_BYTES = 6 * 1024 * 1024;
/** Free pages one trim returns to the file system. */
const HOT_SHELL_INCREMENTAL_VACUUM_MAX_PAGES = 512;
/** An older file without auto-vacuum is rebuilt (on request) once this much of it is free pages. */
export const HOT_SHELL_AUTO_VACUUM_CONVERSION_MIN_FREE_BYTES = 1024 * 1024;

export type CompactMachineStatus = "online" | "idle" | "sleeping" | "offline" | "error";
export type CompactRouteKind = "direct" | "relayed" | "via-home" | "none";

export interface CompactMachineSummary {
  readonly id: string;
  readonly name: string;
  readonly status: CompactMachineStatus;
  readonly route: CompactRouteKind;
  readonly waiting: number;
  readonly running: number;
  readonly unread: number;
  readonly lastActivityMs: number;
  readonly summarySeq: number;
}

export interface HotShellCardSummary {
  readonly environmentId: string;
  readonly threadId: string;
  readonly projectId: string;
  readonly title: string;
  readonly status: "pinned" | "active" | "waiting" | "idle";
  readonly updatedAtMs: number;
  readonly preview?: string;
}

export interface HotShellBotSummary {
  readonly environmentId: string;
  readonly botId: string;
  readonly name: string;
  readonly pinned: boolean;
  readonly unreadCount: number;
}

export interface HotShellInboxCounts {
  readonly needsYou: number;
  readonly unread: number;
  readonly pendingApprovals: number;
}

export interface HotShellSnapshot {
  readonly schemaVersion: typeof HOT_SHELL_SCHEMA_VERSION;
  readonly savedAt: number;
  readonly lastRoute: string | null;
  readonly activeMachineId: string | null;
  readonly machines: ReadonlyArray<CompactMachineSummary>;
  readonly cards: ReadonlyArray<HotShellCardSummary>;
  readonly pinnedBots: ReadonlyArray<HotShellBotSummary>;
  readonly inboxCounts: HotShellInboxCounts;
  readonly cursors: Readonly<Record<string, string>>;
  readonly composerDrafts: Readonly<Record<string, string>>;
  readonly outboxCount: number;
}

export interface HotShellKvStore {
  readonly getStringSync: (key: string) => string | null;
  readonly setStringSync: (key: string, value: string) => void;
  readonly deleteKeySync: (key: string) => void;
  readonly clearAllSync: () => void;
  readonly flushBatchSync?: (
    entries: ReadonlyArray<readonly [key: string, value: string | null]>,
  ) => void;
  readonly flushBatchAsync?: (
    entries: ReadonlyArray<readonly [key: string, value: string | null]>,
  ) => Promise<void>;
  /** Keeps the store under its byte budget, returns free pages and empties the WAL (SQLite only). */
  readonly trimSync?: (options?: HotShellTrimOptions) => HotShellTrimResult;
}

export interface HotShellTrimOptions {
  /** Default HOT_SHELL_KV_MAX_BYTES. */
  readonly maxBytes?: number;
  /**
   * Rebuild a file that predates incremental auto-vacuum once it holds enough free pages. One
   * VACUUM of this small file on the JS thread: ask for it on the way to the background.
   */
  readonly convertAutoVacuum?: boolean;
}

export interface HotShellTrimResult {
  readonly bytesBefore: number;
  readonly evictedKeys: ReadonlyArray<string>;
}

export interface SyncSqliteDatabaseLike {
  readonly execSync: (sql: string) => void;
  readonly getFirstSync: <T>(sql: string, ...params: ReadonlyArray<string | number>) => T | null;
  readonly getAllSync?: <T>(sql: string, ...params: ReadonlyArray<string | number>) => Array<T>;
  readonly runSync: (sql: string, ...params: ReadonlyArray<string | number>) => unknown;
  readonly runAsync?: (sql: string, ...params: ReadonlyArray<string | number>) => Promise<unknown>;
  readonly withTransactionAsync?: (task: () => Promise<void>) => Promise<void>;
  readonly withExclusiveTransactionAsync?: (
    task: (transaction: {
      readonly runAsync: (sql: string, ...params: ReadonlyArray<string | number>) => Promise<unknown>;
    }) => Promise<void>,
  ) => Promise<void>;
}

export interface HotShellWriteResult {
  readonly bytes: number;
  readonly snapshot: HotShellSnapshot;
}

export interface HotShellStore {
  readonly kv: HotShellKvStore;
  readonly readHotShellSnapshotSync: () => HotShellSnapshot | null;
  readonly writeHotShellSnapshotSync: (
    snapshot: HotShellSnapshot,
    maxBytes?: number,
  ) => HotShellWriteResult;
  readonly writeHotShellSnapshotAsync: (
    snapshot: HotShellSnapshot,
    maxBytes?: number,
  ) => Promise<HotShellWriteResult>;
  readonly clearHotShellSnapshotSync: () => void;
}

const CARD_PRIORITY: Readonly<Record<HotShellCardSummary["status"], number>> = {
  pinned: 0,
  waiting: 1,
  active: 2,
  idle: 3,
};

/** The whole UTF-8 length (one argument: a second one never caps it). */
export function utf8ByteLength(value: string): number {
  return sharedUtf8ByteLength(value);
}

export function createMemoryKvBackend(): HotShellKvStore {
  const entries = new Map<string, string>();
  return {
    getStringSync: (key) => entries.get(key) ?? null,
    setStringSync: (key, value) => {
      entries.set(key, value);
    },
    deleteKeySync: (key) => {
      entries.delete(key);
    },
    clearAllSync: () => {
      entries.clear();
    },
  };
}

export function createSqliteSyncKvBackend(database: SyncSqliteDatabaseLike): HotShellKvStore {
  // auto_vacuum first: a new file takes it only before its first table.
  database.execSync(
    `PRAGMA auto_vacuum = INCREMENTAL;
     PRAGMA journal_mode = WAL;
     PRAGMA synchronous = NORMAL;
     PRAGMA busy_timeout = 5000;
     PRAGMA temp_store = MEMORY;
     PRAGMA journal_size_limit = ${HOT_SHELL_JOURNAL_SIZE_LIMIT_BYTES};
     PRAGMA cache_size = -2000;
     CREATE TABLE IF NOT EXISTS hot_shell_kv (
       key TEXT PRIMARY KEY NOT NULL,
       value TEXT NOT NULL,
       updated_at INTEGER NOT NULL
     ) WITHOUT ROWID;`,
  );

  // Retire the old launch preferences without parsing them or taking a write lock on clean installs.
  // Cleanup must never make an otherwise usable database fall back to in-memory storage.
  const retiredKey = "goat.mobile.part12.v1";
  try {
    if (database.getFirstSync("SELECT 1 FROM hot_shell_kv WHERE key = ?", retiredKey) !== null) {
      database.runSync("DELETE FROM hot_shell_kv WHERE key = ?", retiredKey);
    }
  } catch {
    console.warn("Could not remove retired mobile preferences. Will retry on the next open.");
  }

  const upsertSql = `INSERT INTO hot_shell_kv (key, value, updated_at)
         VALUES (?, ?, ?)
         ON CONFLICT (key) DO UPDATE SET
           value = excluded.value,
           updated_at = excluded.updated_at`;

  const runAsync = database.runAsync;
  const maxUpsertsPerStatement = 300;
  const maxDeletesPerStatement = 500;
  const maxReadCacheEntries = 256;
  const maxReadCacheValueBytes = 4096;
  const maxReadCacheTotalBytes = 256 * 1024;
  const readCache = new Map<string, { readonly value: string | null; readonly bytes: number }>();
  let readCacheTotalBytes = 0;
  let cacheEpoch = 0;
  const keyVersion = new Map<string, number>();

  const maxKeyVersionEntries = 1024;
  let nextKeyVersion = 0;
  const bumpKey = (key: string): number => {
    const next = (nextKeyVersion += 1);
    if (keyVersion.has(key)) {
      keyVersion.delete(key);
    } else if (keyVersion.size >= maxKeyVersionEntries) {
      const oldest = keyVersion.keys().next();
      if (!oldest.done) keyVersion.delete(oldest.value);
    }
    keyVersion.set(key, next);
    return next;
  };

  const cacheEvict = (key: string) => {
    const existing = readCache.get(key);
    if (existing !== undefined) {
      readCache.delete(key);
      readCacheTotalBytes -= existing.bytes;
    }
  };

  const cacheSet = (key: string, value: string | null) => {
    cacheEvict(key);
    // UTF-8 byte length is always >= JS UTF-16 code unit length, so oversized payloads
    // short-circuit in O(1) without scanning megabytes in JS.
    if (value !== null && value.length > maxReadCacheValueBytes) return;
    const bytes = value === null ? 0 : utf8ByteLength(value);
    if (bytes > maxReadCacheValueBytes) return;
    while (
      readCache.size >= maxReadCacheEntries ||
      (readCache.size > 0 && readCacheTotalBytes + bytes > maxReadCacheTotalBytes)
    ) {
      const oldest = readCache.keys().next();
      if (oldest.done) break;
      cacheEvict(oldest.value);
    }
    readCache.set(key, { value, bytes });
    readCacheTotalBytes += bytes;
  };

  const flushBatchSync = (
    entries: ReadonlyArray<readonly [key: string, value: string | null]>,
  ) => {
    if (entries.length === 0) return;
    const deduped = new Map<string, string | null>();
    for (const [key, value] of entries) {
      deduped.set(key, value);
    }
    const upserts: Array<readonly [string, string]> = [];
    const deletes: Array<string> = [];
    for (const [key, value] of deduped) {
      bumpKey(key);
      cacheEvict(key);
      if (value === null) deletes.push(key);
      else upserts.push([key, value]);
    }
    const now = Date.now();
    for (let i = 0; i < upserts.length; i += maxUpsertsPerStatement) {
      const chunk = upserts.slice(i, i + maxUpsertsPerStatement);
      const placeholders = chunk.map(() => "(?, ?, ?)").join(", ");
      const params: Array<string | number> = [];
      for (const [key, value] of chunk) {
        params.push(key, value, now);
      }
      database.runSync(
        `INSERT INTO hot_shell_kv (key, value, updated_at)
         VALUES ${placeholders}
         ON CONFLICT (key) DO UPDATE SET
           value = excluded.value,
           updated_at = excluded.updated_at`,
        ...params,
      );
      for (const [key, value] of chunk) {
        cacheSet(key, value);
      }
    }
    for (let i = 0; i < deletes.length; i += maxDeletesPerStatement) {
      const chunk = deletes.slice(i, i + maxDeletesPerStatement);
      const placeholders = chunk.map(() => "?").join(", ");
      database.runSync(
        `DELETE FROM hot_shell_kv WHERE key IN (${placeholders})`,
        ...chunk,
      );
      for (const key of chunk) {
        cacheSet(key, null);
      }
    }
  };

  const getAllSync = database.getAllSync;
  const trimSync = (options?: HotShellTrimOptions): HotShellTrimResult => {
    const maxBytes = options?.maxBytes ?? HOT_SHELL_KV_MAX_BYTES;
    // octet_length reads record headers only; no value is copied into JS.
    const total =
      database.getFirstSync<{ readonly bytes: number }>(
        "SELECT COALESCE(SUM(octet_length(key) + octet_length(value)), 0) AS bytes FROM hot_shell_kv",
      )?.bytes ?? 0;
    let evictedKeys: Array<string> = [];
    if (total > maxBytes && typeof getAllSync === "function") {
      const candidates = getAllSync.call(
        database,
        HOT_SHELL_EVICTION_CANDIDATES_SQL,
      ) as Array<HotShellEvictionCandidate>;
      const plan = planHotShellEviction(candidates, total - maxBytes);
      evictedKeys = plan.keys;
      // Delete first, shorten the baseline index only after: a failed delete must leave every stored
      // baseline listed, because unpairing finds a machine's baselines through that index.
      flushBatchSync(plan.keys.map((key) => [key, null]));
      if (plan.threadKeys.length > 0) {
        const gone = new Set(plan.threadKeys);
        const rawIndex = database.getFirstSync<{ readonly value: string }>(
          "SELECT value FROM hot_shell_kv WHERE key = ?",
          THREAD_BASELINE_INDEX_KEY,
        )?.value;
        if (rawIndex !== undefined) {
          const index = parseThreadBaselineIndex(rawIndex, 0);
          flushBatchSync([
            [
              THREAD_BASELINE_INDEX_KEY,
              serializeThreadBaselineIndex(index.filter((entry) => !gone.has(entry.key))),
            ],
          ]);
        }
      }
    }
    const pages = database.getFirstSync<{
      readonly autoVacuum: number;
      readonly freePages: number;
      readonly pageSize: number;
    }>(
      `SELECT (SELECT auto_vacuum FROM pragma_auto_vacuum) AS autoVacuum,
              (SELECT freelist_count FROM pragma_freelist_count) AS freePages,
              (SELECT page_size FROM pragma_page_size) AS pageSize`,
    );
    if (pages?.autoVacuum === 2) {
      database.execSync(`PRAGMA incremental_vacuum(${HOT_SHELL_INCREMENTAL_VACUUM_MAX_PAGES});`);
    } else if (
      options?.convertAutoVacuum === true &&
      pages !== null &&
      pages.freePages * pages.pageSize >= HOT_SHELL_AUTO_VACUUM_CONVERSION_MIN_FREE_BYTES
    ) {
      // A file from before this version has no auto-vacuum: one VACUUM applies the mode set on open.
      database.execSync("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;");
    }
    database.execSync("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA shrink_memory;");
    return { bytesBefore: total, evictedKeys };
  };

  return {
    trimSync,
    getStringSync: (key) => {
      const cached = readCache.get(key);
      if (cached !== undefined) {
        return cached.value;
      }
      const row = database.getFirstSync<{ readonly value: string }>(
        "SELECT value FROM hot_shell_kv WHERE key = ?",
        key,
      );
      const value = row?.value ?? null;
      cacheSet(key, value);
      return value;
    },
    setStringSync: (key, value) => {
      bumpKey(key);
      cacheEvict(key);
      database.runSync(upsertSql, key, value, Date.now());
      cacheSet(key, value);
    },
    deleteKeySync: (key) => {
      bumpKey(key);
      cacheEvict(key);
      database.runSync("DELETE FROM hot_shell_kv WHERE key = ?", key);
      cacheSet(key, null);
    },
    clearAllSync: () => {
      cacheEpoch += 1;
      keyVersion.clear();
      database.runSync("DELETE FROM hot_shell_kv");
      readCache.clear();
      readCacheTotalBytes = 0;
    },
    flushBatchSync,
    ...(typeof runAsync === "function"
      ? {
          // Run single-statement multi-row upserts/deletes directly on the configured connection
          // so WAL + synchronous=NORMAL + busy_timeout=5000 stay in effect (expo-sqlite's
          // withExclusiveTransactionAsync opens a fresh connection without those pragmas).
          flushBatchAsync: async (
            entries: ReadonlyArray<readonly [key: string, value: string | null]>,
          ) => {
            if (entries.length === 0) return;
            const startEpoch = cacheEpoch;
            const deduped = new Map<string, string | null>();
            for (const [key, value] of entries) {
              deduped.set(key, value);
            }
            const expectedVersions = new Map<string, number>();
            const upserts: Array<readonly [string, string]> = [];
            const deletes: Array<string> = [];
            for (const [key, value] of deduped) {
              expectedVersions.set(key, bumpKey(key));
              if (value === null) deletes.push(key);
              else upserts.push([key, value]);
            }
            const now = Date.now();
            for (let i = 0; i < upserts.length; i += maxUpsertsPerStatement) {
              if (cacheEpoch !== startEpoch) return;
              const chunk = upserts.slice(i, i + maxUpsertsPerStatement);
              const placeholders = chunk.map(() => "(?, ?, ?)").join(", ");
              const params: Array<string | number> = [];
              for (const [key, value] of chunk) {
                params.push(key, value, now);
              }
              await runAsync.call(
                database,
                `INSERT INTO hot_shell_kv (key, value, updated_at)
                 VALUES ${placeholders}
                 ON CONFLICT (key) DO UPDATE SET
                   value = excluded.value,
                   updated_at = excluded.updated_at`,
                ...params,
              );
              if (cacheEpoch !== startEpoch) return;
              for (const [key, value] of chunk) {
                if (keyVersion.get(key) === expectedVersions.get(key)) {
                  cacheSet(key, value);
                }
              }
            }
            for (let i = 0; i < deletes.length; i += maxDeletesPerStatement) {
              if (cacheEpoch !== startEpoch) return;
              const chunk = deletes.slice(i, i + maxDeletesPerStatement);
              const placeholders = chunk.map(() => "?").join(", ");
              await runAsync.call(
                database,
                `DELETE FROM hot_shell_kv WHERE key IN (${placeholders})`,
                ...chunk,
              );
              if (cacheEpoch !== startEpoch) return;
              for (const key of chunk) {
                if (keyVersion.get(key) === expectedVersions.get(key)) {
                  cacheSet(key, null);
                }
              }
            }
          },
        }
      : {}),
  };
}

function tryOpenExpoSqliteSyncBackend(): HotShellKvStore | null {
  if (typeof require !== "function") return null;
  try {
    // Load expo-sqlite lazily so Node/Vitest environments fall back cleanly without native bindings.
    const sqliteModule = require("expo-sqlite") as {
      readonly openDatabaseSync?: (name: string) => SyncSqliteDatabaseLike;
    };
    if (typeof sqliteModule.openDatabaseSync !== "function") return null;
    const db = sqliteModule.openDatabaseSync(HOT_SHELL_DATABASE_NAME);
    return createSqliteSyncKvBackend(db);
  } catch {
    return null;
  }
}

function normalizeMachine(machine: CompactMachineSummary): CompactMachineSummary {
  return {
    id: machine.id,
    name: machine.name.slice(0, 32),
    status: machine.status,
    route: machine.route,
    waiting: Math.max(0, Math.floor(machine.waiting)),
    running: Math.max(0, Math.floor(machine.running)),
    unread: Math.max(0, Math.floor(machine.unread)),
    lastActivityMs: Math.floor(machine.lastActivityMs),
    summarySeq: Math.max(0, Math.floor(machine.summarySeq)),
  };
}

function normalizeCards(cards: ReadonlyArray<HotShellCardSummary>): Array<HotShellCardSummary> {
  return [...cards]
    .sort((left, right) => {
      const priorityDiff = CARD_PRIORITY[left.status] - CARD_PRIORITY[right.status];
      if (priorityDiff !== 0) return priorityDiff;
      return right.updatedAtMs - left.updatedAtMs;
    })
    .slice(0, HOT_SHELL_MAX_CARDS)
    .map((card) => ({
      environmentId: card.environmentId,
      threadId: card.threadId,
      projectId: card.projectId,
      title: card.title.slice(0, 120),
      status: card.status,
      updatedAtMs: Math.floor(card.updatedAtMs),
      ...(card.preview !== undefined ? { preview: card.preview.slice(0, 200) } : {}),
    }));
}

function trimRecordEntries(
  record: Readonly<Record<string, string>>,
  maxEntryLength: number,
  maxCount: number,
): Record<string, string> {
  const result: Record<string, string> = {};
  let count = 0;
  for (const [key, value] of Object.entries(record)) {
    if (count >= maxCount) break;
    result[key] = value.slice(0, maxEntryLength);
    count += 1;
  }
  return result;
}

export function compactHotShellSnapshot(
  input: HotShellSnapshot,
  maxBytes = HOT_SHELL_MAX_BYTES,
): { readonly snapshot: HotShellSnapshot; readonly encoded: string; readonly bytes: number } {
  const budget = Math.max(256, maxBytes);
  let candidate: HotShellSnapshot = {
    schemaVersion: HOT_SHELL_SCHEMA_VERSION,
    savedAt: Math.floor(input.savedAt),
    lastRoute: input.lastRoute,
    activeMachineId: input.activeMachineId,
    machines: input.machines.slice(0, HOT_SHELL_MAX_MACHINES).map(normalizeMachine),
    cards: normalizeCards(input.cards),
    pinnedBots: input.pinnedBots.slice(0, HOT_SHELL_MAX_MACHINES),
    inboxCounts: {
      needsYou: Math.max(0, Math.floor(input.inboxCounts.needsYou)),
      unread: Math.max(0, Math.floor(input.inboxCounts.unread)),
      pendingApprovals: Math.max(0, Math.floor(input.inboxCounts.pendingApprovals)),
    },
    cursors: { ...input.cursors },
    composerDrafts: { ...input.composerDrafts },
    outboxCount: Math.max(0, Math.floor(input.outboxCount)),
  };

  let encoded = JSON.stringify(candidate);
  let bytes = utf8ByteLength(encoded);
  if (bytes <= budget) {
    return { snapshot: candidate, encoded, bytes };
  }

  // Pass 1: drop optional card previews first.
  candidate = {
    ...candidate,
    cards: candidate.cards.map(({ preview: _preview, ...rest }) => rest),
  };
  encoded = JSON.stringify(candidate);
  bytes = utf8ByteLength(encoded);
  if (bytes <= budget) {
    return { snapshot: candidate, encoded, bytes };
  }

  // Pass 2: trim composer drafts to stay compact.
  for (const [maxLen, maxEntries] of [
    [512, 20],
    [128, 10],
    [0, 0],
  ] as const) {
    candidate = {
      ...candidate,
      composerDrafts:
        maxEntries === 0 ? {} : trimRecordEntries(candidate.composerDrafts, maxLen, maxEntries),
    };
    encoded = JSON.stringify(candidate);
    bytes = utf8ByteLength(encoded);
    if (bytes <= budget) {
      return { snapshot: candidate, encoded, bytes };
    }
  }

  // Pass 3: drop lower-priority cards until within budget.
  let cards = [...candidate.cards];
  while (cards.length > 0 && bytes > budget) {
    cards = cards.slice(0, Math.floor(cards.length / 2));
    candidate = { ...candidate, cards };
    encoded = JSON.stringify(candidate);
    bytes = utf8ByteLength(encoded);
  }
  if (bytes <= budget) {
    return { snapshot: candidate, encoded, bytes };
  }

  // Pass 4: trim cursors and pinned bots if an unusually tight budget was requested.
  candidate = { ...candidate, cursors: {}, pinnedBots: [] };
  encoded = JSON.stringify(candidate);
  bytes = utf8ByteLength(encoded);
  if (bytes <= budget) {
    return { snapshot: candidate, encoded, bytes };
  }

  // Pass 5: trim machines until within budget.
  let machines = [...candidate.machines];
  while (machines.length > 0 && bytes > budget) {
    machines = machines.slice(0, Math.floor(machines.length / 2));
    candidate = { ...candidate, machines };
    encoded = JSON.stringify(candidate);
    bytes = utf8ByteLength(encoded);
  }

  return { snapshot: candidate, encoded, bytes };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function decodeHotShellSnapshot(raw: string): HotShellSnapshot | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!isRecord(parsed)) return null;
  if (parsed.schemaVersion !== HOT_SHELL_SCHEMA_VERSION) return null;
  if (
    typeof parsed.savedAt !== "number" ||
    (parsed.lastRoute !== null && typeof parsed.lastRoute !== "string") ||
    (parsed.activeMachineId !== null && typeof parsed.activeMachineId !== "string") ||
    !Array.isArray(parsed.machines) ||
    !Array.isArray(parsed.cards) ||
    !Array.isArray(parsed.pinnedBots) ||
    !isRecord(parsed.inboxCounts) ||
    !isRecord(parsed.cursors) ||
    !isRecord(parsed.composerDrafts) ||
    typeof parsed.outboxCount !== "number"
  ) {
    return null;
  }
  return parsed as unknown as HotShellSnapshot;
}

export function createHotShellStore(kv?: HotShellKvStore): HotShellStore {
  const backend = kv ?? createMemoryKvBackend();
  // In-memory L0 cache avoids repeated synchronous SQLite reads + JSON.parse once populated.
  let cachedSnapshot: HotShellSnapshot | null | undefined = undefined;
  return {
    kv: backend,
    readHotShellSnapshotSync: () => {
      if (cachedSnapshot !== undefined) return cachedSnapshot;
      try {
        const raw = backend.getStringSync(HOT_SHELL_SNAPSHOT_KEY);
        if (raw === null || raw.trim() === "") {
          cachedSnapshot = null;
          return null;
        }
        cachedSnapshot = decodeHotShellSnapshot(raw);
        return cachedSnapshot;
      } catch {
        return null;
      }
    },
    writeHotShellSnapshotSync: (snapshot, maxBytes = HOT_SHELL_MAX_BYTES) => {
      const compacted = compactHotShellSnapshot(snapshot, maxBytes);
      cachedSnapshot = compacted.snapshot;
      backend.setStringSync(HOT_SHELL_SNAPSHOT_KEY, compacted.encoded);
      return { bytes: compacted.bytes, snapshot: compacted.snapshot };
    },
    writeHotShellSnapshotAsync: async (snapshot, maxBytes = HOT_SHELL_MAX_BYTES) => {
      const compacted = compactHotShellSnapshot(snapshot, maxBytes);
      cachedSnapshot = compacted.snapshot;
      if (backend.flushBatchAsync !== undefined) {
        await backend.flushBatchAsync([[HOT_SHELL_SNAPSHOT_KEY, compacted.encoded]]);
      } else {
        backend.setStringSync(HOT_SHELL_SNAPSHOT_KEY, compacted.encoded);
      }
      return { bytes: compacted.bytes, snapshot: compacted.snapshot };
    },
    clearHotShellSnapshotSync: () => {
      cachedSnapshot = null;
      backend.deleteKeySync(HOT_SHELL_SNAPSHOT_KEY);
    },
  };
}

let singletonStore: HotShellStore | null = null;
let singletonDurable = false;

function getDefaultHotShellStore(): HotShellStore {
  if (singletonStore === null) {
    const sqliteBackend = tryOpenExpoSqliteSyncBackend();
    singletonDurable = sqliteBackend !== null;
    singletonStore = createHotShellStore(sqliteBackend ?? createMemoryKvBackend());
  }
  return singletonStore;
}

/**
 * Returns true when the default hot-shell KV store is backed by durable synchronous SQLite
 * (`expo-sqlite`) rather than the ephemeral in-memory fallback.
 */
export function isDurableHotShellStorageAvailable(): boolean {
  getDefaultHotShellStore();
  return singletonDurable;
}

export const defaultHotShellKvStore: HotShellKvStore = {
  getStringSync: (key) => getDefaultHotShellStore().kv.getStringSync(key),
  setStringSync: (key, value) => getDefaultHotShellStore().kv.setStringSync(key, value),
  deleteKeySync: (key) => getDefaultHotShellStore().kv.deleteKeySync(key),
  clearAllSync: () => getDefaultHotShellStore().kv.clearAllSync(),
  flushBatchSync: (entries) => {
    const kv = getDefaultHotShellStore().kv;
    if (kv.flushBatchSync !== undefined) {
      kv.flushBatchSync(entries);
      return;
    }
    for (const [key, value] of entries) {
      if (value === null) kv.deleteKeySync(key);
      else kv.setStringSync(key, value);
    }
  },
  flushBatchAsync: async (entries) => {
    const kv = getDefaultHotShellStore().kv;
    if (kv.flushBatchAsync !== undefined) {
      await kv.flushBatchAsync(entries);
      return;
    }
    for (const [key, value] of entries) {
      if (value === null) kv.deleteKeySync(key);
      else kv.setStringSync(key, value);
    }
  },
  trimSync: (options) =>
    getDefaultHotShellStore().kv.trimSync?.(options) ?? { bytesBefore: 0, evictedKeys: [] },
};

/**
 * Keeps goat-hot-shell.db under HOT_SHELL_KV_MAX_BYTES and folds its WAL back into the file. Best
 * effort (a locked database waits for the next trim); in-memory storage has nothing to trim.
 */
export function trimHotShellStorage(options?: HotShellTrimOptions): HotShellTrimResult | null {
  const kv = getDefaultHotShellStore().kv;
  if (kv.trimSync === undefined) return null;
  try {
    return kv.trimSync(options);
  } catch (cause) {
    console.warn("[hot-shell-store] trim failed; the next trim retries", cause);
    return null;
  }
}

/**
 * Synchronous Frame-0 L1 hot-shell read (0 awaits).
 */
export function readHotShellSnapshotSync(): HotShellSnapshot | null {
  return getDefaultHotShellStore().readHotShellSnapshotSync();
}

export function writeHotShellSnapshotSync(
  snapshot: HotShellSnapshot,
  maxBytes = HOT_SHELL_MAX_BYTES,
): HotShellWriteResult {
  return getDefaultHotShellStore().writeHotShellSnapshotSync(snapshot, maxBytes);
}

/**
 * Updates the in-memory L1 hot-shell snapshot immediately and persists to SQLite asynchronously
 * (`runAsync` via `flushBatchAsync`) so typing and live WS traffic never block the JS thread.
 */
export function writeHotShellSnapshotAsync(
  snapshot: HotShellSnapshot,
  maxBytes = HOT_SHELL_MAX_BYTES,
): Promise<HotShellWriteResult> {
  return getDefaultHotShellStore().writeHotShellSnapshotAsync(snapshot, maxBytes);
}

/** Quiet time after the last keystroke before a scheduled composer draft write lands. */
export const HOT_SHELL_DRAFT_WRITE_DELAY_MS = 400;

const pendingComposerDraftWrites = new Map<string, string>();
let pendingComposerDraftTimer: ReturnType<typeof setTimeout> | null = null;

function cancelPendingComposerDraftTimer(): void {
  if (pendingComposerDraftTimer === null) return;
  clearTimeout(pendingComposerDraftTimer);
  pendingComposerDraftTimer = null;
}

/** Folds every waiting draft update (and this one, when given) into the next snapshot. */
function takeUpdatedHotShellDraftSnapshot(draftKey?: string, text?: string): HotShellSnapshot {
  if (draftKey !== undefined && text !== undefined) pendingComposerDraftWrites.set(draftKey, text);
  cancelPendingComposerDraftTimer();
  const updates = [...pendingComposerDraftWrites];
  pendingComposerDraftWrites.clear();
  const existing = readHotShellSnapshotSync();
  const nextDrafts: Record<string, string> = { ...existing?.composerDrafts };
  for (const [key, value] of updates) {
    if (value.length === 0) {
      delete nextDrafts[key];
    } else {
      nextDrafts[key] = value;
    }
  }
  return existing
    ? {
        ...existing,
        savedAt: Date.now(),
        composerDrafts: nextDrafts,
      }
    : {
        schemaVersion: HOT_SHELL_SCHEMA_VERSION,
        savedAt: Date.now(),
        lastRoute: null,
        activeMachineId: null,
        machines: [],
        cards: [],
        pinnedBots: [],
        inboxCounts: { needsYou: 0, unread: 0, pendingApprovals: 0 },
        cursors: {},
        composerDrafts: nextDrafts,
        outboxCount: 0,
      };
}

/**
 * Synchronously updates a single composer draft entry inside the L1 hot-shell snapshot so
 * text typed during thread hydration is immediately reflected on Frame 0.
 */
export function updateHotShellComposerDraftSync(
  draftKey: string,
  text: string,
): HotShellWriteResult {
  return writeHotShellSnapshotSync(takeUpdatedHotShellDraftSnapshot(draftKey, text));
}

/**
 * Updates a single composer draft entry in memory immediately and writes to SQLite asynchronously
 * so typing during thread hydration never invokes synchronous `database.runSync` per keystroke.
 */
export function updateHotShellComposerDraftAsync(
  draftKey: string,
  text: string,
): Promise<HotShellWriteResult> {
  return writeHotShellSnapshotAsync(takeUpdatedHotShellDraftSnapshot(draftKey, text));
}

/**
 * Records a composer draft for the L1 hot-shell snapshot without touching it on the keystroke:
 * one asynchronous write lands once typing pauses for HOT_SHELL_DRAFT_WRITE_DELAY_MS. Each
 * write re-encodes the whole snapshot (up to HOT_SHELL_MAX_BYTES), which is too slow to repeat
 * for every character.
 */
export function scheduleHotShellComposerDraftWrite(draftKey: string, text: string): void {
  pendingComposerDraftWrites.set(draftKey, text);
  if (pendingComposerDraftTimer !== null) clearTimeout(pendingComposerDraftTimer);
  pendingComposerDraftTimer = setTimeout(() => {
    void flushHotShellComposerDraftWrites();
  }, HOT_SHELL_DRAFT_WRITE_DELAY_MS);
}

/** Writes every scheduled composer draft now, in one snapshot write; null when none wait. */
export function flushHotShellComposerDraftWrites(): Promise<HotShellWriteResult | null> {
  if (pendingComposerDraftWrites.size === 0) {
    cancelPendingComposerDraftTimer();
    return Promise.resolve(null);
  }
  return writeHotShellSnapshotAsync(takeUpdatedHotShellDraftSnapshot());
}

export const CATALOG_METADATA_KEY = "goat.catalog.metadata.v2";

/**
 * Synchronously reads the persisted Hub environment ID from local catalog metadata (0 awaits),
 * returning null if unavailable or unreadable. Kept in hot-shell-store so callers avoid pulling
 * expo-secure-store onto startup or Node test paths.
 */
export function readStoredHubEnvironmentIdSync(
  localStore: HotShellKvStore = defaultHotShellKvStore,
): EnvironmentId | null {
  try {
    const raw = localStore.getStringSync(CATALOG_METADATA_KEY);
    if (raw === null || raw.trim() === "") return null;
    const parsedEnvelope = JSON.parse(raw) as unknown;
    if (!isRecord(parsedEnvelope) || parsedEnvelope.schemaVersion !== 2) return null;
    if (typeof parsedEnvelope.metadataDocumentRaw !== "string") return null;
    const parsedDoc = JSON.parse(parsedEnvelope.metadataDocumentRaw) as unknown;
    if (!isRecord(parsedDoc)) return null;
    const hub = parsedDoc.hub;
    if (!isRecord(hub)) return null;
    const environmentId = hub.environmentId;
    return typeof environmentId === "string" && environmentId.length > 0
      ? (environmentId as EnvironmentId)
      : null;
  } catch {
    return null;
  }
}

export function clearHotShellSnapshotSync(): void {
  getDefaultHotShellStore().clearHotShellSnapshotSync();
}

const hotShellStoreResetHooks = new Set<() => void>();

export function registerHotShellStoreResetHook(hook: () => void): () => void {
  hotShellStoreResetHooks.add(hook);
  return () => {
    hotShellStoreResetHooks.delete(hook);
  };
}

export function resetHotShellStoreForTests(
  kv?: HotShellKvStore,
  options?: { readonly durable?: boolean },
): HotShellStore {
  singletonDurable = options?.durable ?? false;
  singletonStore = createHotShellStore(kv ?? createMemoryKvBackend());
  cancelPendingComposerDraftTimer();
  pendingComposerDraftWrites.clear();
  for (const hook of hotShellStoreResetHooks) {
    try {
      hook();
    } catch {
      // Best-effort test reset hook.
    }
  }
  return singletonStore;
}

/**
 * Installs a Rust-backed KV adapter as the default hot-shell store. Defaults `durable` to `false`
 * unless the caller guarantees synchronous on-disk durability so callers relying on synchronous
 * durability (`isDurableHotShellStorageAvailable()`) are never misled by async write-behind queues.
 */
export function installRustHotShellKvBackend(
  kv: HotShellKvStore,
  options?: { readonly durable?: boolean },
): HotShellStore {
  singletonDurable = options?.durable ?? false;
  singletonStore = createHotShellStore(kv);
  return singletonStore;
}
