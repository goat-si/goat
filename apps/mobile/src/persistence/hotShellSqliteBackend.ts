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
import type {
  HotShellKvStore,
  HotShellTrimOptions,
  HotShellTrimResult,
  SyncSqliteDatabaseLike,
} from "./hotShellKvTypes";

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
    const bytes = value === null ? 0 : sharedUtf8ByteLength(value);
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
      ) as ReadonlyArray<HotShellEvictionCandidate>;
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
