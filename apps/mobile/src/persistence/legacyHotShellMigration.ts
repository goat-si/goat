/**
 * One-time safe upgrade migration from legacy `expo-sqlite` (`goat-hot-shell.db` / `hot_shell_kv`)
 * into the unified Rust `goat2-client-cache` KV store (`kv_entries`).
 *
 * Guarantees:
 * - Read-only against legacy `goat-hot-shell.db`: never drops tables, deletes files, or takes a write lock.
 * - Bounded paginated reads (500 rows/page) and bounded Rust delta commits (<= 500 ops, <= 4 MiB).
 * - Preserves existing Rust `kv_entries` rows (`INSERT OR IGNORE` semantics) so interrupted retries
 *   never clobber newer committed Rust data.
 * - Captures concurrent JS writes hitting `defaultHotShellKvStore` during async migration/hydration
 *   and replays them atomically onto `RustShellKvAdapter` at swap time.
 * - Commits the migration sentinel ONLY after every legacy page commits, hydrates priority hot keys
 *   (hot-shell snapshot, catalog metadata, crash-latches, retirement markers) into L0 cache, and
 *   closes the legacy `expo-sqlite` handle so zero `expo-sqlite` file locks survive into steady state
 *   or background suspend.
 */

import {
  CATALOG_METADATA_KEY,
  HOT_SHELL_SNAPSHOT_KEY,
  beginRustHotShellMigrationOverlay,
  cancelRustHotShellMigrationOverlay,
  closeLegacyHotShellSqliteHandle,
  completeRustHotShellBackendInstall,
  getOpenedLegacyHotShellSqliteHandle,
  tryOpenLegacyHotShellSqliteDatabase,
  utf8ByteLength,
  type SyncSqliteDatabaseLike,
} from "./hot-shell-store";
import type { RustShellKvAdapter } from "./rustShellKvAdapter";
import {
  RUST_SHELL_LEGACY_MIGRATION_SENTINEL_KEY,
  RUST_SHELL_MAX_KV_BATCH_BYTES,
  RUST_SHELL_MAX_KV_OPS_PER_TX,
  type RustShellKvEntry,
  type RustShellStoreNative,
} from "./rustShellStoreTypes";

export const LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY = RUST_SHELL_LEGACY_MIGRATION_SENTINEL_KEY;

/** Retired legacy keys that must never be carried forward into Rust `kv_entries`. */
const LEGACY_HOT_SHELL_RETIRED_KEYS = new Set<string>(["goat.mobile.part12.v1"]);

/** Rust `goat2-client-cache` `kv_entries` byte caps (`crates/goat2-client-cache/src/model.rs`). */
const MAX_RUST_KV_KEY_BYTES = 512;
const MAX_RUST_KV_VALUE_BYTES = 1024 * 1024;
const LEGACY_READ_PAGE_SIZE = 500;

/**
 * Critical synchronous startup keys hydrated last into the bounded 256-entry L0 cache so bulk
 * entries never evict Frame-0 snapshot, catalog metadata, crash-latches, or conversation index.
 */
export const PRIORITY_HOT_SHELL_KV_KEYS: ReadonlyArray<string> = [
  HOT_SHELL_SNAPSHOT_KEY,
  CATALOG_METADATA_KEY,
  "goat.mobile.pen_transport.v1",
  "goat.mobile.pen_services.v1",
  "goat2:conversation-cache-index",
];

export type LegacyHotShellMigrationResult =
  | { readonly status: "migrated"; readonly imported: number; readonly skipped: number }
  | { readonly status: "already-migrated"; readonly imported: 0; readonly skipped: 0 }
  | {
      readonly status: "deferred";
      readonly reason: string;
      readonly imported: number;
      readonly skipped: number;
    };

interface LegacyHotShellRow {
  readonly key: string;
  readonly value: string;
  readonly updated_at?: number;
}

export interface MigrateLegacyHotShellOptions {
  readonly native: RustShellStoreNative;
  readonly kvAdapter: RustShellKvAdapter;
  readonly nowMs?: () => number;
  /** Optional custom opener for legacy `goat-hot-shell.db` (used in tests with Node `DatabaseSync`). */
  readonly openLegacyDb?: () => SyncSqliteDatabaseLike | null;
  /** Whether to install `kvAdapter.kv` as the default `hot-shell-store` backend once ready (default true). */
  readonly installDefaultBackend?: boolean;
}

function closeDatabaseBestEffort(db: SyncSqliteDatabaseLike | null): void {
  if (db === null) return;
  try {
    if (typeof db.closeSync === "function") {
      db.closeSync();
    } else if (typeof db.closeAsync === "function") {
      void db.closeAsync().catch(() => undefined);
    }
  } catch {
    // Ignore close errors on already-closed or test-mocked handles.
  }
}

function hasLegacyHotShellTable(db: SyncSqliteDatabaseLike): boolean {
  try {
    const row = db.getFirstSync<{ readonly name?: string }>(
      "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'hot_shell_kv'",
    );
    return row?.name === "hot_shell_kv";
  } catch {
    return false;
  }
}

function readLegacyPage(
  db: SyncSqliteDatabaseLike,
  afterKey: string | null,
  limit: number,
): ReadonlyArray<LegacyHotShellRow> {
  if (typeof db.getAllSync === "function") {
    return afterKey === null
      ? db.getAllSync<LegacyHotShellRow>(
          "SELECT key, value, updated_at FROM hot_shell_kv ORDER BY key ASC LIMIT ?",
          limit,
        )
      : db.getAllSync<LegacyHotShellRow>(
          "SELECT key, value, updated_at FROM hot_shell_kv WHERE key > ? ORDER BY key ASC LIMIT ?",
          afterKey,
          limit,
        );
  }
  const rows: Array<LegacyHotShellRow> = [];
  let cursor = afterKey;
  for (let i = 0; i < limit; i += 1) {
    const row =
      cursor === null
        ? db.getFirstSync<LegacyHotShellRow>(
            "SELECT key, value, updated_at FROM hot_shell_kv ORDER BY key ASC LIMIT 1",
          )
        : db.getFirstSync<LegacyHotShellRow>(
            "SELECT key, value, updated_at FROM hot_shell_kv WHERE key > ? ORDER BY key ASC LIMIT 1",
            cursor,
          );
    if (row === null || typeof row.key !== "string") break;
    rows.push(row);
    cursor = row.key;
  }
  return rows;
}

function isMigratableEntry(row: LegacyHotShellRow): boolean {
  if (typeof row.key !== "string" || typeof row.value !== "string") return false;
  if (row.key.length === 0 || LEGACY_HOT_SHELL_RETIRED_KEYS.has(row.key)) return false;
  if (utf8ByteLength(row.key) > MAX_RUST_KV_KEY_BYTES) return false;
  if (utf8ByteLength(row.value) > MAX_RUST_KV_VALUE_BYTES) return false;
  return true;
}

async function hydrateAdapterPriorityFirst(kvAdapter: RustShellKvAdapter): Promise<void> {
  await kvAdapter.hydratePrefix("");
  // Hydrate retirement markers and critical startup keys last so they occupy MRU slots in the
  // bounded 256-entry L0 cache even when > 256 total KV rows exist in Rust SQLite.
  await kvAdapter.hydratePrefix("resume-retired:");
  await kvAdapter.hydrateKeys(PRIORITY_HOT_SHELL_KV_KEYS);
}

/**
 * Safely migrates legacy `goat-hot-shell.db` KV rows into Rust `goat2-client-cache` once,
 * hydrates `kvAdapter` from Rust `kv_entries`, atomically installs `kvAdapter.kv` as the default
 * `hot-shell-store` backend (replaying any concurrent overlay writes), and closes the legacy
 * `expo-sqlite` handle so zero `expo-sqlite` locks remain open.
 */
export async function migrateLegacyHotShellToRust(
  options: MigrateLegacyHotShellOptions,
): Promise<LegacyHotShellMigrationResult> {
  const { native, kvAdapter } = options;
  const nowMs = options.nowMs ?? (() => Date.now());
  const installDefault = options.installDefaultBackend ?? true;

  const overlay = installDefault ? beginRustHotShellMigrationOverlay() : null;
  let customLegacyDb: SyncSqliteDatabaseLike | null = null;
  let openedSingletonLegacyTemporarily = false;

  const finalizeInstall = async () => {
    await hydrateAdapterPriorityFirst(kvAdapter);
    if (installDefault && overlay !== null) {
      completeRustHotShellBackendInstall(kvAdapter.kv, overlay, { durable: true });
    }
    if (customLegacyDb !== null) {
      closeDatabaseBestEffort(customLegacyDb);
      customLegacyDb = null;
    }
  };

  try {
    const sentinel = await native.getKv(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY, null);
    if (sentinel !== null) {
      await finalizeInstall();
      return { status: "already-migrated", imported: 0, skipped: 0 };
    }

    let legacyDb: SyncSqliteDatabaseLike | null = null;
    if (options.openLegacyDb !== undefined) {
      customLegacyDb = options.openLegacyDb();
      legacyDb = customLegacyDb;
    } else {
      const alreadyOpen = getOpenedLegacyHotShellSqliteHandle();
      if (alreadyOpen !== null) {
        legacyDb = alreadyOpen;
      } else {
        legacyDb = tryOpenLegacyHotShellSqliteDatabase();
        openedSingletonLegacyTemporarily = legacyDb !== null;
      }
    }

    let imported = 0;
    let skipped = 0;

    if (legacyDb !== null && hasLegacyHotShellTable(legacyDb)) {
      let afterKey: string | null = null;
      while (true) {
        const page = readLegacyPage(legacyDb, afterKey, LEGACY_READ_PAGE_SIZE);
        if (page.length === 0) break;

        const candidates: Array<RustShellKvEntry> = [];
        for (const row of page) {
          if (!isMigratableEntry(row)) {
            skipped += 1;
            continue;
          }
          const updatedAt =
            typeof row.updated_at === "number" && Number.isFinite(row.updated_at)
              ? Math.floor(row.updated_at)
              : nowMs();
          candidates.push({
            key: row.key,
            value: row.value,
            version: 1,
            updatedAtMs: updatedAt,
            expiresAtMs: null,
          });
        }

        if (candidates.length > 0) {
          const existingRows = await native.getKvBatch(
            candidates.map((entry) => entry.key),
            null,
          );
          const existingKeys = new Set(existingRows.map((entry) => entry.key));
          const toInsert: Array<RustShellKvEntry> = [];
          for (const entry of candidates) {
            if (existingKeys.has(entry.key)) {
              skipped += 1;
            } else {
              toInsert.push(entry);
            }
          }

          let chunk: Array<RustShellKvEntry> = [];
          let chunkBytes = 0;
          const flushChunk = async (): Promise<string | null> => {
            if (chunk.length === 0) return null;
            const batch = chunk;
            chunk = [];
            chunkBytes = 0;
            const outcome = await native.syncShellDelta([], [], batch, [], true);
            if (outcome.status !== "saved") {
              return outcome.reason;
            }
            imported += batch.length;
            return null;
          };

          for (const entry of toInsert) {
            const entryBytes = utf8ByteLength(entry.key) + utf8ByteLength(entry.value);
            if (
              chunk.length >= RUST_SHELL_MAX_KV_OPS_PER_TX ||
              (chunk.length > 0 && chunkBytes + entryBytes > RUST_SHELL_MAX_KV_BATCH_BYTES)
            ) {
              const deferredReason = await flushChunk();
              if (deferredReason !== null) {
                if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
                return { status: "deferred", reason: deferredReason, imported, skipped };
              }
            }
            chunk.push(entry);
            chunkBytes += entryBytes;
          }
          const deferredReason = await flushChunk();
          if (deferredReason !== null) {
            if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
            return { status: "deferred", reason: deferredReason, imported, skipped };
          }
        }

        if (page.length < LEGACY_READ_PAGE_SIZE) break;
        const last = page[page.length - 1];
        if (last === undefined) break;
        afterKey = last.key;
      }
    }

    const ts = nowMs();
    const sentinelPayload = JSON.stringify({
      v: 1,
      migratedAtMs: ts,
      importedCount: imported,
      skippedCount: skipped,
    });
    const sentinelOutcome = await native.putKv(
      LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY,
      sentinelPayload,
      1,
      ts,
      null,
      true,
    );
    if (sentinelOutcome.status !== "saved") {
      if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
      return { status: "deferred", reason: sentinelOutcome.reason, imported, skipped };
    }

    await finalizeInstall();
    return { status: "migrated", imported, skipped };
  } catch (cause) {
    if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
    throw cause;
  } finally {
    if (customLegacyDb !== null) {
      closeDatabaseBestEffort(customLegacyDb);
    }
    if (openedSingletonLegacyTemporarily) {
      closeLegacyHotShellSqliteHandle();
    }
  }
}
