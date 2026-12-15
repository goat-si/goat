import { openMigratedMobileDatabase } from "./mobile-database-migration";
import type { EnvironmentId } from "@goat2/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type { SQLiteDatabase } from "expo-sqlite";
import { loadFileSystem } from "../native/lazyNativeModules";

const DATABASE_SCHEMA_VERSION = 2;
const LEGACY_CACHE_DIRECTORIES = [
  "connection-shell-snapshots",
  "shell-snapshots",
  "connection-thread-snapshots",
  "connection-server-configs",
  "connection-vcs-refs",
] as const;

export const ClientCacheKind = Schema.Literals([
  "shell",
  "thread",
  "server-config",
  "vcs-refs",
  "project-favicon",
  "pull-request",
]);
export type ClientCacheKind = typeof ClientCacheKind.Type;

export const SQLITE_TAIL_PAGE_LIMIT = 50;
export const SQLITE_LRU_MAX_BYTES = 200 * 1024 * 1024;
export const SQLITE_LRU_MAX_THREADS = 500;

export interface ShellCacheRow {
  readonly rowKey: string;
  readonly payload: string;
}

export interface ShellCacheRowsWrite {
  readonly environmentId: EnvironmentId;
  /** Drop every stored row of the environment (and its legacy single-row snapshot) first. */
  readonly replaceAll: boolean;
  /**
   * Write only if this row still exists, checked inside the transaction. A clear that went
   * around the writer (Settings clears through this service) makes the write report "stale".
   */
  readonly requireRow?: string;
  readonly upserts: ReadonlyArray<ShellCacheRow>;
  readonly deletes: ReadonlyArray<string>;
}

export type ShellCacheRowsWriteResult = "written" | "stale";

export interface TailCachePageRow {
  readonly environmentId: EnvironmentId;
  readonly cacheKey: string;
  readonly payload: string;
  readonly updatedAt: number;
}

export interface LoadTailCachePageInput {
  readonly environmentId?: EnvironmentId;
  readonly kind: ClientCacheKind;
  readonly limit?: number;
  readonly beforeUpdatedAt?: number;
}

export interface PruneLruCacheOptions {
  readonly maxBytes?: number;
  readonly maxThreads?: number;
  readonly protectedThreadKeys?: ReadonlySet<string>;
  readonly protectedCacheKeys?: ReadonlySet<string>;
}

export interface PruneLruCacheResult {
  readonly evictedThreads: number;
  readonly evictedOtherRows: number;
  readonly remainingThreads: number;
  readonly remainingBytes: number;
}

export interface ClientCacheSummaryRow {
  readonly environmentId: EnvironmentId;
  readonly kind: ClientCacheKind;
  readonly recordCount: number;
  readonly payloadBytes: number;
}

export interface StoredPreferencesJson {
  readonly payload: string;
  readonly updatedAt: number;
}

const ClientCacheSummaryRows = Schema.Array(
  Schema.Struct({
    environmentId: Schema.String,
    kind: ClientCacheKind,
    recordCount: Schema.Number,
    payloadBytes: Schema.Number,
  }),
);

const MobileDatabaseOperation = Schema.Literals([
  "open",
  "migrate",
  "load-cache",
  "load-shell-rows",
  "save-shell-rows",
  "load-tail-cache-page",
  "list-cache",
  "save-cache",
  "remove-cache",
  "prune-lru-cache",
  "sweep-bot-summary-cache",
  "delete-bot-summary-cache",
  "clear-cache-kind",
  "clear-environment-cache",
  "clear-all-caches",
  "reclaim-space",
  "inspect-caches",
  "load-preferences",
  "save-preferences",
  "load-note-outbox",
  "save-note-outbox",
  "remove-note-outbox",
]);

export class MobileDatabaseError extends Schema.TaggedError<MobileDatabaseError>()(
  "MobileDatabaseError",
  {
    operation: MobileDatabaseOperation,
    cause: Schema.Defect(),
  },
) {
  override get message(): string {
    return `Mobile database operation failed: ${this.operation}.`;
  }
}

function databaseError(operation: typeof MobileDatabaseOperation.Type) {
  return (cause: unknown) => new MobileDatabaseError({ operation, cause });
}

interface LegacyCacheRecord {
  readonly environmentId: string;
  readonly kind: ClientCacheKind;
  readonly cacheKey: string;
  readonly schemaVersion: number;
  readonly payload: string;
}

function objectRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>) : null;
}

export function decodeLegacyCacheRecord(
  directoryName: (typeof LEGACY_CACHE_DIRECTORIES)[number],
  payload: string,
): LegacyCacheRecord | null {
  let parsed: Record<string, unknown> | null;
  try {
    parsed = objectRecord(JSON.parse(payload));
  } catch {
    return null;
  }
  if (
    parsed === null ||
    typeof parsed.environmentId !== "string" ||
    typeof parsed.schemaVersion !== "number"
  ) {
    return null;
  }

  switch (directoryName) {
    case "connection-shell-snapshots":
    case "shell-snapshots":
      return {
        environmentId: parsed.environmentId,
        kind: "shell",
        cacheKey: "snapshot",
        schemaVersion: parsed.schemaVersion,
        payload,
      };
    case "connection-thread-snapshots":
      return typeof parsed.threadId === "string"
        ? {
            environmentId: parsed.environmentId,
            kind: "thread",
            cacheKey: parsed.threadId,
            schemaVersion: parsed.schemaVersion,
            payload,
          }
        : null;
    case "connection-server-configs":
      return {
        environmentId: parsed.environmentId,
        kind: "server-config",
        cacheKey: "config",
        schemaVersion: parsed.schemaVersion,
        payload,
      };
    case "connection-vcs-refs":
      return typeof parsed.cwd === "string"
        ? {
            environmentId: parsed.environmentId,
            kind: "vcs-refs",
            cacheKey: parsed.cwd,
            schemaVersion: parsed.schemaVersion,
            payload,
          }
        : null;
  }
}

async function migrateLegacyFileCaches(database: SQLiteDatabase): Promise<boolean> {
  try {
    const { Directory, File, Paths } = await loadFileSystem();
    let complete = true;
    const listFiles = (
      directory: InstanceType<typeof Directory>,
    ): Array<InstanceType<typeof File>> =>
      directory.list().flatMap((entry) => (entry instanceof File ? [entry] : listFiles(entry)));

    for (const directoryName of LEGACY_CACHE_DIRECTORIES) {
      try {
        const directory = new Directory(Paths.document, directoryName);
        if (!directory.exists) continue;
        for (const file of listFiles(directory)) {
          const payload = await file.text();
          const record = decodeLegacyCacheRecord(directoryName, payload);
          if (record === null) continue;
          await database.runAsync(
            `INSERT INTO client_cache
              (environment_id, kind, cache_key, schema_version, payload, updated_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT (environment_id, kind, cache_key) DO NOTHING`,
            record.environmentId,
            record.kind,
            record.cacheKey,
            record.schemaVersion,
            record.payload,
            Date.now(),
          );
        }
        // Keep the original cache files available to builds using the retained database.
      } catch (cause) {
        complete = false;
        console.warn(`[mobile-database] could not migrate legacy cache ${directoryName}`, cause);
      }
    }
    return complete;
  } catch (cause) {
    console.warn("[mobile-database] could not load legacy cache migration", cause);
    return false;
  }
}

// Local metadata is outside the ID space of paired environments.
export const botSummaryLocalId = "" as EnvironmentId;
export const botSummaryCloudAccountKey = "goat-bot-summary-cloud-account";
export const botSummaryPurgeKey = "goat-bot-summary-purge";
export const botSummaryGlobalPurgeKey = "goat-bot-summary-purge-all";

export class MobileDatabase extends Context.Service<
  MobileDatabase,
  {
    readonly loadNoteOutbox: Effect.Effect<ReadonlyArray<string>, MobileDatabaseError>;
    readonly saveNoteOutbox: (
      environmentId: string,
      path: string,
      payload: string,
      updatedAt: number,
    ) => Effect.Effect<void, MobileDatabaseError>;
    readonly removeNoteOutbox: (
      environmentId: string,
      path: string,
    ) => Effect.Effect<void, MobileDatabaseError>;
    readonly loadCache: (
      environmentId: EnvironmentId,
      kind: ClientCacheKind,
      cacheKey: string,
    ) => Effect.Effect<Option.Option<string>, MobileDatabaseError>;
    readonly loadTailCachePage?: (
      input: LoadTailCachePageInput,
    ) => Effect.Effect<ReadonlyArray<TailCachePageRow>, MobileDatabaseError>;
    readonly listCache: (
      kind: ClientCacheKind,
    ) => Effect.Effect<ReadonlyArray<string>, MobileDatabaseError>;
    readonly saveCache: (
      environmentId: EnvironmentId,
      kind: ClientCacheKind,
      cacheKey: string,
      schemaVersion: number,
      payload: string,
    ) => Effect.Effect<void, MobileDatabaseError>;
    readonly removeCache: (
      environmentId: EnvironmentId,
      kind: ClientCacheKind,
      cacheKey: string,
    ) => Effect.Effect<void, MobileDatabaseError>;
    /** The environment's per-row shell cache (head, projects, order and one row per thread). */
    readonly loadShellRows?: (
      environmentId: EnvironmentId,
    ) => Effect.Effect<ReadonlyArray<ShellCacheRow>, MobileDatabaseError>;
    /** Writes one shell cache change in a single transaction; only changed rows travel. */
    readonly saveShellRows?: (
      write: ShellCacheRowsWrite,
    ) => Effect.Effect<ShellCacheRowsWriteResult, MobileDatabaseError>;
    readonly pruneLruCache?: (
      options?: PruneLruCacheOptions,
    ) => Effect.Effect<PruneLruCacheResult, MobileDatabaseError>;
    readonly sweepBotSummaryCache: (
      expiredBefore?: number,
    ) => Effect.Effect<void, MobileDatabaseError>;
    readonly deleteBotSummaryCache: (
      environmentId: EnvironmentId | null,
    ) => Effect.Effect<void, MobileDatabaseError>;
    readonly clearCacheKind: (
      environmentId: EnvironmentId,
      kind: ClientCacheKind,
    ) => Effect.Effect<void, MobileDatabaseError>;
    readonly clearEnvironmentCache: (
      environmentId: EnvironmentId,
    ) => Effect.Effect<void, MobileDatabaseError>;
    readonly clearAllCaches: Effect.Effect<void, MobileDatabaseError>;
    /** Returns the pages a clear freed to the phone: rewrites the file and empties the WAL. */
    readonly reclaimSpace?: Effect.Effect<void, MobileDatabaseError>;
    readonly inspectCaches: Effect.Effect<
      ReadonlyArray<ClientCacheSummaryRow>,
      MobileDatabaseError
    >;
    readonly loadPreferencesJson: Effect.Effect<
      Option.Option<StoredPreferencesJson>,
      MobileDatabaseError
    >;
    readonly savePreferencesJson: (
      payload: string,
      updatedAt: number,
    ) => Effect.Effect<void, MobileDatabaseError>;
  }
>()("@goat/mobile/persistence/MobileDatabase") {}

const makeAvailable = Effect.gen(function* () {
  const database = yield* Effect.acquireRelease(
    Effect.tryPromise({
      try: openMigratedMobileDatabase,
      catch: databaseError("open"),
    }),
    // Refresh planner statistics and fold the WAL back into the file before the connection goes.
    // Best effort: a failed PRAGMA must not keep the connection open.
    (openDatabase) =>
      Effect.tryPromise(() =>
        openDatabase.execAsync("PRAGMA optimize; PRAGMA wal_checkpoint(TRUNCATE);"),
      ).pipe(
        Effect.ignore,
        Effect.andThen(Effect.tryPromise(() => openDatabase.closeAsync()).pipe(Effect.ignore)),
      ),
  );

  yield* Effect.tryPromise({
    try: async () => {
      await database.execAsync(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000; PRAGMA temp_store = MEMORY; PRAGMA foreign_keys = ON;",
      );
      // Some v2 files predate the cache indexes. Check all four tables and three indexes
      // in the version read before skipping the exclusive schema transaction.
      const schema = await database.getFirstAsync<{
        readonly user_version: number;
        readonly required_objects: number;
      }>(`SELECT user_version, COUNT(m.name) AS required_objects
          FROM pragma_user_version
          LEFT JOIN sqlite_master AS m ON
            (m.type = 'table' AND m.tbl_name = m.name AND m.name IN (
              'client_cache', 'shell_cache_rows', 'note_outbox', 'client_preferences'
            )) OR
            (m.type = 'index' AND m.tbl_name = 'client_cache' AND m.name IN (
              'client_cache_environment_updated', 'client_cache_kind_env_updated', 'client_cache_kind_lru'
            ))
          GROUP BY user_version`);
      if (schema?.user_version !== DATABASE_SCHEMA_VERSION || schema.required_objects !== 7) {
        await database.withExclusiveTransactionAsync(async (transaction) => {
          await transaction.execAsync(`
              CREATE TABLE IF NOT EXISTS client_cache (
                environment_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                cache_key TEXT NOT NULL,
                schema_version INTEGER NOT NULL,
                payload TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (environment_id, kind, cache_key)
              ) WITHOUT ROWID;

              CREATE INDEX IF NOT EXISTS client_cache_environment_updated
                ON client_cache (environment_id, updated_at DESC);

              CREATE INDEX IF NOT EXISTS client_cache_kind_env_updated
                ON client_cache (kind, environment_id, updated_at DESC, cache_key DESC);

              CREATE INDEX IF NOT EXISTS client_cache_kind_lru
                ON client_cache (kind, updated_at DESC, environment_id, cache_key);

              CREATE TABLE IF NOT EXISTS shell_cache_rows (
                environment_id TEXT NOT NULL,
                row_key TEXT NOT NULL,
                payload TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (environment_id, row_key)
              ) WITHOUT ROWID;

              CREATE TABLE IF NOT EXISTS note_outbox (
                environment_id TEXT NOT NULL,
                path TEXT NOT NULL,
                payload TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (environment_id, path)
              ) WITHOUT ROWID;

              CREATE TABLE IF NOT EXISTS client_preferences (
                singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
                payload TEXT NOT NULL,
                updated_at INTEGER NOT NULL
              );
            `);
        });
      }
      if ((schema?.user_version ?? 0) < DATABASE_SCHEMA_VERSION) {
        const migrated =
          (schema?.user_version ?? 0) >= 1 || (await migrateLegacyFileCaches(database));
        if (migrated) {
          await database.execAsync(`PRAGMA user_version = ${DATABASE_SCHEMA_VERSION};`);
        }
      }
      // SQLite's recommended call for a long-lived connection: analyze only what the indexes need.
      await database.execAsync("PRAGMA optimize=0x10002;");
    },
    catch: databaseError("migrate"),
  });

  return MobileDatabase.of({
    loadNoteOutbox: Effect.tryPromise({
      try: () =>
        database.getAllAsync<{ readonly payload: string }>(
          "SELECT payload FROM note_outbox ORDER BY updated_at",
        ),
      catch: databaseError("load-note-outbox"),
    }).pipe(Effect.map((rows) => rows.map((row) => row.payload))),
    saveNoteOutbox: (environmentId, path, payload, updatedAt) =>
      Effect.tryPromise({
        try: () =>
          database.runAsync(
            `INSERT INTO note_outbox (environment_id, path, payload, updated_at)
        VALUES (?, ?, ?, ?) ON CONFLICT (environment_id, path) DO UPDATE SET
        payload = excluded.payload, updated_at = excluded.updated_at`,
            environmentId,
            path,
            payload,
            updatedAt,
          ),
        catch: databaseError("save-note-outbox"),
      }).pipe(Effect.asVoid),
    removeNoteOutbox: (environmentId, path) =>
      Effect.tryPromise({
        try: () =>
          database.runAsync(
            "DELETE FROM note_outbox WHERE environment_id = ? AND path = ?",
            environmentId,
            path,
          ),
        catch: databaseError("remove-note-outbox"),
      }).pipe(Effect.asVoid),
    loadCache: Effect.fn("MobileDatabase.loadCache")((environmentId, kind, cacheKey) =>
      Effect.tryPromise({
        try: () =>
          database.getFirstAsync<{ readonly payload: string }>(
            `SELECT payload
                     FROM client_cache
                     WHERE environment_id = ? AND kind = ? AND cache_key = ?
                       AND (kind != 'pull-request' OR updated_at >= ?)`,
            environmentId,
            kind,
            cacheKey,
            Date.now() - 30 * 24 * 60 * 60_000,
          ),
        catch: databaseError("load-cache"),
      }).pipe(Effect.map((row) => Option.fromNullishOr(row?.payload))),
    ),
    loadTailCachePage: Effect.fn("MobileDatabase.loadTailCachePage")((input) =>
      Effect.tryPromise({
        try: async () => {
          const limit = Math.max(1, Math.min(SQLITE_TAIL_PAGE_LIMIT, Math.floor(input.limit ?? SQLITE_TAIL_PAGE_LIMIT)));
          const clauses = ["kind = ?"];
          const params: Array<string | number> = [input.kind];
          if (input.environmentId !== undefined) {
            clauses.push("environment_id = ?");
            params.push(input.environmentId);
          }
          if (input.beforeUpdatedAt !== undefined) {
            clauses.push("updated_at < ?");
            params.push(input.beforeUpdatedAt);
          }
          params.push(limit);
          const rows = await database.getAllAsync<{
            readonly environmentId: string;
            readonly cacheKey: string;
            readonly payload: string;
            readonly updatedAt: number;
          }>(
            `SELECT environment_id AS environmentId, cache_key AS cacheKey, payload, updated_at AS updatedAt
             FROM client_cache
             WHERE ${clauses.join(" AND ")}
             ORDER BY updated_at DESC, cache_key DESC
             LIMIT ?`,
            ...params,
          );
          return rows.map(
            (row): TailCachePageRow => ({
              environmentId: row.environmentId as EnvironmentId,
              cacheKey: row.cacheKey,
              payload: row.payload,
              updatedAt: row.updatedAt,
            }),
          );
        },
        catch: databaseError("load-tail-cache-page"),
      }),
    ),
    listCache: Effect.fn("MobileDatabase.listCache")((kind) =>
      Effect.tryPromise({
        try: () =>
          database.getAllAsync<{ readonly payload: string }>(
            "SELECT payload FROM client_cache WHERE kind = ? ORDER BY updated_at",
            kind,
          ),
        catch: databaseError("list-cache"),
      }).pipe(Effect.map((rows) => rows.map((row) => row.payload))),
    ),
    saveCache: Effect.fn("MobileDatabase.saveCache")(
      (environmentId, kind, cacheKey, schemaVersion, payload) =>
        Effect.tryPromise({
          try: async () => {
            // Bound offline PR caches to 32 MiB and 256 responses per environment; reject huge diffs that would evict everything.
            if (
              kind === "pull-request" &&
              new TextEncoder().encode(payload).length > 4 * 1024 * 1024
            )
              return;
            const save = async (transaction: SQLiteDatabase) => {
              await transaction.runAsync(
                `INSERT INTO client_cache
                  (environment_id, kind, cache_key, schema_version, payload, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?)
                 ON CONFLICT (environment_id, kind, cache_key) DO UPDATE SET
                   schema_version = excluded.schema_version,
                   payload = excluded.payload,
                   updated_at = excluded.updated_at`,
                environmentId,
                kind,
                cacheKey,
                schemaVersion,
                payload,
                Date.now(),
              );
              if (kind === "pull-request") {
                await transaction.runAsync(
                  `DELETE FROM client_cache WHERE environment_id = ? AND kind = 'pull-request'
                   AND cache_key IN (
                     SELECT cache_key FROM (
                       SELECT cache_key, updated_at,
                         ROW_NUMBER() OVER (ORDER BY updated_at DESC, cache_key) AS position,
                         SUM(LENGTH(CAST(payload AS BLOB))) OVER (
                           ORDER BY updated_at DESC, cache_key
                         ) AS total_bytes
                       FROM client_cache WHERE environment_id = ? AND kind = 'pull-request'
                     ) WHERE position > 256 OR total_bytes > 33554432 OR updated_at < ?
                   )`,
                  environmentId,
                  environmentId,
                  Date.now() - 30 * 24 * 60 * 60_000,
                );
              }
            };
            await save(database);
          },
          catch: databaseError("save-cache"),
        }).pipe(Effect.asVoid),
    ),
    removeCache: Effect.fn("MobileDatabase.removeCache")((environmentId, kind, cacheKey) =>
      Effect.tryPromise({
        try: () =>
          database.runAsync(
            `DELETE FROM client_cache
                     WHERE environment_id = ? AND kind = ? AND cache_key = ?`,
            environmentId,
            kind,
            cacheKey,
          ),
        catch: databaseError("remove-cache"),
      }).pipe(Effect.asVoid),
    ),
    loadShellRows: Effect.fn("MobileDatabase.loadShellRows")((environmentId) =>
      Effect.tryPromise({
        try: () =>
          database.getAllAsync<ShellCacheRow>(
            "SELECT row_key AS rowKey, payload FROM shell_cache_rows WHERE environment_id = ?",
            environmentId,
          ),
        catch: databaseError("load-shell-rows"),
      }),
    ),
    saveShellRows: Effect.fn("MobileDatabase.saveShellRows")((write) =>
      Effect.tryPromise({
        try: async (): Promise<ShellCacheRowsWriteResult> => {
          let result: ShellCacheRowsWriteResult = "written";
          await database.withExclusiveTransactionAsync(async (transaction) => {
            if (write.requireRow !== undefined) {
              const present = await transaction.getFirstAsync<{ readonly present: number }>(
                "SELECT 1 AS present FROM shell_cache_rows WHERE environment_id = ? AND row_key = ?",
                write.environmentId,
                write.requireRow,
              );
              if (present === null || present === undefined) {
                result = "stale";
                return;
              }
            }
            if (write.replaceAll) {
              await transaction.runAsync(
                "DELETE FROM shell_cache_rows WHERE environment_id = ?",
                write.environmentId,
              );
              await transaction.runAsync(
                "DELETE FROM client_cache WHERE environment_id = ? AND kind = 'shell' AND cache_key = 'snapshot'",
                write.environmentId,
              );
            }
            const updatedAt = Date.now();
            for (const row of write.upserts) {
              await transaction.runAsync(
                `INSERT INTO shell_cache_rows (environment_id, row_key, payload, updated_at)
                 VALUES (?, ?, ?, ?)
                 ON CONFLICT (environment_id, row_key) DO UPDATE SET
                   payload = excluded.payload, updated_at = excluded.updated_at`,
                write.environmentId,
                row.rowKey,
                row.payload,
                updatedAt,
              );
            }
            for (const rowKey of write.deletes) {
              await transaction.runAsync(
                "DELETE FROM shell_cache_rows WHERE environment_id = ? AND row_key = ?",
                write.environmentId,
                rowKey,
              );
            }
          });
          return result;
        },
        catch: databaseError("save-shell-rows"),
      }),
    ),
    pruneLruCache: Effect.fn("MobileDatabase.pruneLruCache")((options) =>
      Effect.tryPromise({
        try: async (): Promise<PruneLruCacheResult> => {
          const maxBytes = Math.max(0, Math.floor(options?.maxBytes ?? SQLITE_LRU_MAX_BYTES));
          const maxThreads = Math.max(0, Math.floor(options?.maxThreads ?? SQLITE_LRU_MAX_THREADS));
          const protectedThreadKeys = options?.protectedThreadKeys ?? new Set<string>();
          const protectedCacheKeys = options?.protectedCacheKeys ?? new Set<string>();

          const outboxEnvRows = await database.getAllAsync<{ readonly environmentId: string }>(
            "SELECT DISTINCT environment_id AS environmentId FROM note_outbox",
          );
          const outboxEnvironmentIds = new Set(outboxEnvRows.map((row) => row.environmentId));

          const allRows = await database.getAllAsync<{
            readonly environmentId: string;
            readonly kind: ClientCacheKind;
            readonly cacheKey: string;
            readonly updatedAt: number;
            readonly payloadBytes: number;
          }>(
            `SELECT environment_id AS environmentId, kind, cache_key AS cacheKey,
                    updated_at AS updatedAt, LENGTH(CAST(payload AS BLOB)) AS payloadBytes
             FROM client_cache
             ORDER BY updated_at DESC, environment_id ASC, kind ASC, cache_key ASC`,
          );

          const isProtectedRow = (row: (typeof allRows)[number]): boolean => {
            if (
              (row.kind === "shell" && row.cacheKey === botSummaryPurgeKey) ||
              (row.environmentId === botSummaryLocalId &&
                (row.cacheKey === botSummaryCloudAccountKey || row.cacheKey === botSummaryGlobalPurgeKey))
            ) {
              return true;
            }
            if (protectedCacheKeys.has(row.cacheKey)) {
              return true;
            }
            if (
              row.kind === "thread" &&
              protectedThreadKeys.has(`${row.environmentId}:${row.cacheKey}`)
            ) {
              return true;
            }
            if (
              row.kind === "shell" &&
              (row.cacheKey.startsWith("goat-bot-summary:bots") ||
                row.cacheKey.startsWith("goat-bot-summary:asks") ||
                outboxEnvironmentIds.has(row.environmentId))
            ) {
              return true;
            }
            return false;
          };

          const toDelete: Array<(typeof allRows)[number]> = [];
          const deletedKeys = new Set<string>();
          const rowIdentity = (row: (typeof allRows)[number]) =>
            `${row.environmentId}\u0000${row.kind}\u0000${row.cacheKey}`;

          // Phase 1: enforce <= maxThreads on kind = 'thread', protecting pinned bots, needs_you, and outbox entries.
          const threadRows = allRows.filter((row) => row.kind === "thread");
          const protectedThreadsCount = threadRows.filter(isProtectedRow).length;
          let keptUnprotectedThreads = 0;
          const evictableThreadAllowance = Math.max(0, maxThreads - protectedThreadsCount);
          for (const row of threadRows) {
            if (isProtectedRow(row)) continue;
            if (keptUnprotectedThreads < evictableThreadAllowance) {
              keptUnprotectedThreads += 1;
            } else {
              toDelete.push(row);
              deletedKeys.add(rowIdentity(row));
            }
          }

          // Phase 2: enforce <= maxBytes total across remaining cache rows (oldest unprotected first).
          const remainingAfterThreads = allRows.filter((row) => !deletedKeys.has(rowIdentity(row)));
          let totalBytes = remainingAfterThreads.reduce((sum, row) => sum + row.payloadBytes, 0);
          if (totalBytes > maxBytes) {
            // Walk oldest-to-newest and evict unprotected entries until totalBytes <= maxBytes.
            for (let index = remainingAfterThreads.length - 1; index >= 0 && totalBytes > maxBytes; index -= 1) {
              const row = remainingAfterThreads[index];
              if (row === undefined || isProtectedRow(row)) continue;
              toDelete.push(row);
              deletedKeys.add(rowIdentity(row));
              totalBytes -= row.payloadBytes;
            }
          }

          if (toDelete.length > 0) {
            await database.withExclusiveTransactionAsync(async (transaction) => {
              for (const row of toDelete) {
                await transaction.runAsync(
                  `DELETE FROM client_cache
                   WHERE environment_id = ? AND kind = ? AND cache_key = ?`,
                  row.environmentId,
                  row.kind,
                  row.cacheKey,
                );
              }
            });
          }

          let evictedThreads = 0;
          let evictedOtherRows = 0;
          for (const row of toDelete) {
            if (row.kind === "thread") evictedThreads += 1;
            else evictedOtherRows += 1;
          }

          return {
            evictedThreads,
            evictedOtherRows,
            remainingThreads: threadRows.length - evictedThreads,
            remainingBytes: Math.max(0, totalBytes),
          };
        },
        catch: databaseError("prune-lru-cache"),
      }),
    ),
    sweepBotSummaryCache: Effect.fn("MobileDatabase.sweepBotSummaryCache")((expiredBefore) =>
      Effect.tryPromise({
        try: () =>
          // Capture the tombstones before deleting them and their covered rows in the same statement.
          database.runAsync(
            `WITH pending_purges AS MATERIALIZED (
               SELECT environment_id, cache_key FROM client_cache
               WHERE kind = 'shell' AND cache_key IN (?, ?)
             )
             DELETE FROM client_cache
             WHERE kind = 'shell' AND (
               cache_key IN (?, ?, 'goat-bot-summary:bots', 'goat-bot-summary:asks') OR (
                 (cache_key GLOB 'goat-bot-summary:bots:*' OR cache_key GLOB 'goat-bot-summary:asks:*')
                 AND (
                   EXISTS (
                     SELECT 1 FROM pending_purges
                     WHERE cache_key = ? OR environment_id = client_cache.environment_id
                   )
                   OR CASE WHEN json_valid(payload)
                        THEN json_extract(payload, '$.readAt') <= ?
                        ELSE 1 END
                 )
               )
             )`,
            botSummaryPurgeKey,
            botSummaryGlobalPurgeKey,
            botSummaryPurgeKey,
            botSummaryGlobalPurgeKey,
            botSummaryGlobalPurgeKey,
            expiredBefore ?? null,
          ),
        catch: databaseError("sweep-bot-summary-cache"),
      }).pipe(Effect.asVoid),
    ),
    deleteBotSummaryCache: Effect.fn("MobileDatabase.deleteBotSummaryCache")((environmentId) =>
      Effect.tryPromise({
        try: () =>
          database.runAsync(
            `DELETE FROM client_cache
             WHERE kind = 'shell' AND environment_id = COALESCE(?, environment_id)
               AND (cache_key IN ('goat-bot-summary:bots', 'goat-bot-summary:asks')
                 OR cache_key GLOB 'goat-bot-summary:bots:*'
                 OR cache_key GLOB 'goat-bot-summary:asks:*')`,
            environmentId,
          ),
        catch: databaseError("delete-bot-summary-cache"),
      }).pipe(Effect.asVoid),
    ),
    clearCacheKind: Effect.fn("MobileDatabase.clearCacheKind")((environmentId, kind) =>
      Effect.tryPromise({
        try: async () => {
          await database.runAsync(
            "DELETE FROM client_cache WHERE environment_id = ? AND kind = ?",
            environmentId,
            kind,
          );
          if (kind === "shell") {
            await database.runAsync(
              "DELETE FROM shell_cache_rows WHERE environment_id = ?",
              environmentId,
            );
          }
        },
        catch: databaseError("clear-cache-kind"),
      }).pipe(Effect.asVoid),
    ),
    clearEnvironmentCache: Effect.fn("MobileDatabase.clearEnvironmentCache")((environmentId) =>
      Effect.tryPromise({
        try: async () => {
          await database.runAsync("DELETE FROM client_cache WHERE environment_id = ?", environmentId);
          await database.runAsync(
            "DELETE FROM shell_cache_rows WHERE environment_id = ?",
            environmentId,
          );
        },
        catch: databaseError("clear-environment-cache"),
      }).pipe(Effect.asVoid),
    ),
    clearAllCaches: Effect.tryPromise({
      // Keep the last account observation even when the user clears cached content.
      try: async () => {
        await database.runAsync(
          "DELETE FROM client_cache WHERE NOT (environment_id = ? AND kind = 'shell' AND cache_key = ?)",
          botSummaryLocalId,
          botSummaryCloudAccountKey,
        );
        await database.runAsync("DELETE FROM shell_cache_rows");
      },
      catch: databaseError("clear-all-caches"),
    }).pipe(Effect.asVoid),
    reclaimSpace: Effect.tryPromise({
      // VACUUM writes the compacted file through the WAL; the truncating checkpoint then empties it.
      try: async () => {
        await database.execAsync("PRAGMA optimize; VACUUM;");
        const checkpoint = await database.getFirstAsync<{ readonly busy: number }>(
          "PRAGMA wal_checkpoint(TRUNCATE)",
        );
        // A reader on another connection keeps the WAL; report it rather than claim the space.
        if (checkpoint?.busy !== 0) throw new Error("The WAL checkpoint was blocked by a reader.");
      },
      catch: databaseError("reclaim-space"),
    }).pipe(Effect.asVoid),
    inspectCaches: Effect.tryPromise({
      try: () =>
        database.getAllAsync<unknown>(
          // A per-row shell cache counts as one record: it is one snapshot split into rows.
          `SELECT environment_id AS environmentId, kind, SUM(records) AS recordCount,
                  COALESCE(SUM(bytes), 0) AS payloadBytes
           FROM (
             SELECT environment_id, kind, 1 AS records, LENGTH(CAST(payload AS BLOB)) AS bytes
             FROM client_cache
             WHERE environment_id <> ? AND cache_key <> ?
             UNION ALL
             SELECT environment_id, 'shell' AS kind, 1 AS records,
                    SUM(LENGTH(CAST(payload AS BLOB))) AS bytes
             FROM shell_cache_rows
             GROUP BY environment_id
           )
           GROUP BY environment_id, kind
           ORDER BY environment_id, kind`,
          botSummaryLocalId,
          botSummaryPurgeKey,
        ),
      catch: databaseError("inspect-caches"),
    }).pipe(
      Effect.flatMap(Schema.decodeUnknownEffect(ClientCacheSummaryRows)),
      Effect.mapError(databaseError("inspect-caches")),
      Effect.map((rows): ReadonlyArray<ClientCacheSummaryRow> =>
        rows.map((row) => ({
          environmentId: row.environmentId as EnvironmentId,
          kind: row.kind,
          recordCount: row.recordCount,
          payloadBytes: row.payloadBytes,
        })),
      ),
    ),
    loadPreferencesJson: Effect.tryPromise({
      try: () =>
        database.getFirstAsync<StoredPreferencesJson>(
          `SELECT payload, updated_at AS updatedAt
                 FROM client_preferences
                 WHERE singleton = 1`,
        ),
      catch: databaseError("load-preferences"),
    }).pipe(Effect.map(Option.fromNullishOr)),
    savePreferencesJson: Effect.fn("MobileDatabase.savePreferencesJson")((payload, updatedAt) =>
      Effect.tryPromise({
        try: () =>
          database.runAsync(
            `INSERT INTO client_preferences (singleton, payload, updated_at)
                   VALUES (1, ?, ?)
                   ON CONFLICT (singleton) DO UPDATE SET
                     payload = excluded.payload,
                     updated_at = excluded.updated_at`,
            payload,
            updatedAt,
          ),
        catch: databaseError("save-preferences"),
      }).pipe(Effect.asVoid),
    ),
  });
});

function makeUnavailable(error: MobileDatabaseError): MobileDatabase["Service"] {
  const fail = Effect.fail(error);
  return MobileDatabase.of({
    loadNoteOutbox: fail,
    saveNoteOutbox: () => fail,
    removeNoteOutbox: () => fail,
    loadCache: () => fail,
    loadTailCachePage: () => fail,
    listCache: () => fail,
    saveCache: () => fail,
    removeCache: () => fail,
    pruneLruCache: () => fail,
    sweepBotSummaryCache: () => fail,
    deleteBotSummaryCache: () => fail,
    clearCacheKind: () => fail,
    clearEnvironmentCache: () => fail,
    clearAllCaches: fail,
    reclaimSpace: fail,
    inspectCaches: fail,
    loadPreferencesJson: fail,
    savePreferencesJson: () => fail,
  });
}

export const make = Effect.result(makeAvailable).pipe(
  Effect.map((result) =>
    result._tag === "Success" ? result.success : makeUnavailable(result.failure),
  ),
);

export const layer = Layer.effect(MobileDatabase, make);
