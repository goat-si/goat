/**
 * One-time safe upgrade migration from legacy `expo-sqlite` (`goat-hot-shell.db` / `hot_shell_kv`)
 * into the unified Rust `goat2-client-cache` store (`kv_entries` + `shell_cards`).
 *
 * Guarantees:
 * - Distinguishes confirmed absence (`expo-sqlite` unlinked) from SQLite errors (`SQLITE_BUSY`, I/O),
 *   propagating real errors so a locked DB never commits a false completion sentinel.
 * - Tracks staged keys (`version === 1` + staging manifest) so interrupted retries update modified
 *   legacy rows, apply legacy deletions (tombstones), and still preserve independently committed
 *   steady-state Rust rows (`version >= 2`).
 * - Converts legacy shell cursor+baseline pairs (`goat2:shell-cold-index:*` and `goat2:shell-baseline:*`)
 *   into native Rust `shell_cards` + `goat2:shell-rust-baseline:*` manifests so `loadCursor` /
 *   `loadBaseline` immediately read migrated resume state.
 * - Blocks completion (never drops durable data) if a durable row exceeds Rust's key/value caps.
 * - Verifies consistent active native lifecycle generation around reads so deferred native reads
 *   can never masquerade as missing data.
 * - Commits overlay writes (including snapshot & scheduled composer drafts) ATOMICALLY in the same
 *   `syncShellDelta` transaction as the migration sentinel, hydrates ONLY required startup keys and
 *   authoritative non-evictable retirement markers (never scanning the entire DB), marks legacy DB
 *   as migrated, and closes the legacy handle cleanly.
 */

import {
  CATALOG_METADATA_KEY,
  HOT_SHELL_SNAPSHOT_KEY,
  LEGACY_DB_MIGRATED_MARKER_KEY,
  beginRustHotShellMigrationOverlay,
  cancelRustHotShellMigrationOverlay,
  closeLegacyHotShellSqliteHandle,
  commitRustHotShellMigrationOverlay,
  completeRustHotShellBackendInstall,
  flushScheduledHotShellDraftsToActiveStore,
  isLegacyHotShellOwnedBySingleton,
  notifyHotShellBackendInstalled,
  openLegacyHotShellSqliteForMigration,
  peekRustHotShellMigrationOverlay,
  utf8ByteLength,
  type HotShellKvStore,
  type SyncSqliteDatabaseLike,
} from "./hot-shell-store";
import type { RustShellKvAdapter } from "./rustShellKvAdapter";
import type { RustShellCardSync } from "./rustShellStore";
import {
  RUST_SHELL_LEGACY_MIGRATION_SENTINEL_KEY,
  RUST_SHELL_LEGACY_STAGING_KEY,
  RUST_SHELL_MAX_KV_BATCH_BYTES,
  RUST_SHELL_MAX_KV_OPS_PER_TX,
  isDisposableCacheKvKey,
  type RustShellKvEntry,
  type RustShellStoreNative,
} from "./rustShellStoreTypes";
import {
  createShellColdIndexMemo,
  readShellColdIndex,
  writeShellColdIndexOrRustDelta,
} from "./shell-cold-index";

export const LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY = RUST_SHELL_LEGACY_MIGRATION_SENTINEL_KEY;

const LEGACY_HOT_SHELL_RETIRED_KEYS = new Set<string>(["goat.mobile.part12.v1"]);
const MAX_RUST_KV_KEY_BYTES = 512;
const MAX_RUST_KV_VALUE_BYTES = 1024 * 1024;
const LEGACY_READ_PAGE_SIZE = 100;
const LEGACY_SHELL_COLD_HEADER_PREFIX = "goat2:shell-index:";
const LEGACY_SHELL_BASELINE_PREFIX = "goat2:shell-baseline:";
const LEGACY_SHELL_CURSOR_PREFIX = "goat2:shell-cursor:";

/** Startup-critical keys hydrated via targeted `getKvBatch` (never full-table `hydratePrefix("")`). */
export const PRIORITY_HOT_SHELL_KV_KEYS: ReadonlyArray<string> = [
  HOT_SHELL_SNAPSHOT_KEY,
  CATALOG_METADATA_KEY,
  "goat.mobile.pen_transport.v1",
  "goat.mobile.pen_services.v1",
  "goat2:conversation-cache-index",
  RUST_SHELL_LEGACY_MIGRATION_SENTINEL_KEY,
];

export type LegacyHotShellMigrationResult =
  | { readonly status: "migrated"; readonly imported: number; readonly skipped: number }
  | { readonly status: "already-migrated"; readonly imported: 0; readonly skipped: 0 }
  | {
      readonly status: "deferred";
      readonly reason: string;
      readonly imported: number;
      readonly skipped: number;
    }
  | {
      readonly status: "blocked";
      readonly reason: string;
      readonly key: string;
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
  readonly cardSync?: RustShellCardSync;
  readonly nowMs?: () => number;
  /** Optional custom opener for legacy `goat-hot-shell.db` (returns null ONLY for confirmed absence). */
  readonly openLegacyDb?: () => SyncSqliteDatabaseLike | null;
  /** Whether to install `kvAdapter.kv` as the default `hot-shell-store` backend once ready (default true). */
  readonly installDefaultBackend?: boolean;
}

function isActiveNativePhase(phase: string | undefined): boolean {
  if (phase === undefined) return true;
  const normalized = phase.toLowerCase();
  return normalized === "active" || normalized === "resuming";
}

async function captureNativeReadGuard(
  native: RustShellStoreNative,
): Promise<{ readonly ok: true; readonly generation: number | undefined } | { readonly ok: false; readonly reason: string }> {
  if (typeof native.status !== "function") return { ok: true, generation: undefined };
  const status = await native.status();
  if (status === null) return { ok: true, generation: undefined };
  if (!isActiveNativePhase(status.phase)) {
    return { ok: false, reason: `native-${status.phase ?? "inactive"}` };
  }
  return { ok: true, generation: status.generation };
}

async function verifyNativeReadGuard(
  native: RustShellStoreNative,
  expectedGeneration: number | undefined,
): Promise<string | null> {
  if (typeof native.status !== "function") return null;
  const status = await native.status();
  if (status === null) return null;
  if (!isActiveNativePhase(status.phase)) return `native-${status.phase ?? "inactive"}`;
  if (expectedGeneration !== undefined && status.generation !== expectedGeneration) {
    return "lifecycle-generation-changed";
  }
  return null;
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
    // Best-effort close on custom handles.
  }
}

function markLegacyDbMigratedBestEffort(db: SyncSqliteDatabaseLike | null, now: number): void {
  if (db === null) return;
  try {
    const table = db.getFirstSync<{ readonly name?: string }>(
      "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'hot_shell_kv'",
    );
    if (table?.name !== "hot_shell_kv") return;
    db.runSync(
      `INSERT INTO hot_shell_kv (key, value, updated_at)
       VALUES (?, ?, ?)
       ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at`,
      LEGACY_DB_MIGRATED_MARKER_KEY,
      "1",
      now,
    );
  } catch {
    // Legacy DB may be read-only; Rust sentinel remains authoritative.
  }
}

/** Checks whether `hot_shell_kv` exists. Propagates real SQLite errors (`SQLITE_BUSY`, I/O). */
function hasLegacyHotShellTable(db: SyncSqliteDatabaseLike): boolean {
  const row = db.getFirstSync<{ readonly name?: string }>(
    "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'hot_shell_kv'",
  );
  return row?.name === "hot_shell_kv";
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

function createReadOnlyLegacyKvView(db: SyncSqliteDatabaseLike): HotShellKvStore {
  return {
    getStringSync: (key) => {
      const row = db.getFirstSync<{ readonly value: string }>(
        "SELECT value FROM hot_shell_kv WHERE key = ?",
        key,
      );
      return row?.value ?? null;
    },
    setStringSync: () => undefined,
    deleteKeySync: () => undefined,
    clearAllSync: () => undefined,
  };
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function isValidLegacyCursor(v: unknown): boolean {
  return (
    isPlainObject(v) &&
    typeof v.epoch === "string" &&
    typeof v.cardSeq === "number" &&
    Number.isFinite(v.cardSeq)
  );
}

function isValidLegacyCard(v: unknown): boolean {
  return (
    isPlainObject(v) &&
    typeof v.id === "string" &&
    v.id.length > 0 &&
    typeof v.cardSeq === "number" &&
    Number.isFinite(v.cardSeq) &&
    isPlainObject(v.engine)
  );
}

function parseLegacyShellBaseline(raw: string): {
  readonly cursor: unknown;
  readonly cards: ReadonlyArray<Record<string, unknown>>;
  readonly inbox?: ReadonlyArray<Record<string, unknown>>;
} | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isPlainObject(parsed) || !isValidLegacyCursor(parsed.cursor) || !Array.isArray(parsed.cards)) {
      return null;
    }
    for (const card of parsed.cards) {
      if (!isValidLegacyCard(card)) return null;
    }
    const inbox =
      Array.isArray(parsed.inbox) && parsed.inbox.every(isPlainObject)
        ? (parsed.inbox as ReadonlyArray<Record<string, unknown>>)
        : undefined;
    return {
      cursor: parsed.cursor,
      cards: parsed.cards as ReadonlyArray<Record<string, unknown>>,
      ...(inbox !== undefined ? { inbox } : {}),
    };
  } catch {
    return null;
  }
}

function decodeStagingKeys(raw: string | null): Set<string> {
  if (raw === null) return new Set();
  try {
    const parsed: unknown = JSON.parse(raw);
    if (Array.isArray(parsed) && parsed.every((k) => typeof k === "string")) {
      return new Set(parsed);
    }
  } catch {
    // Ignore malformed staging manifest.
  }
  return new Set();
}

function isLegacyShellIndexOrBaselineKey(key: string): boolean {
  return (
    key.startsWith(LEGACY_SHELL_COLD_HEADER_PREFIX) ||
    key.startsWith(LEGACY_SHELL_BASELINE_PREFIX) ||
    key.startsWith(LEGACY_SHELL_CURSOR_PREFIX)
  );
}

/** Recognizes production `shell-cold-index.ts` header values (`<16-hex-hash>{"v":2,...,"chunks":[...]}`). */
function isShellColdIndexHeaderValue(raw: string): boolean {
  if (raw.length <= 16) return false;
  try {
    const parsed: unknown = JSON.parse(raw.slice(16));
    return (
      isPlainObject(parsed) &&
      parsed.v === 2 &&
      Array.isArray(parsed.chunks) &&
      isValidLegacyCursor(parsed.cursor)
    );
  } catch {
    return false;
  }
}

async function hydrateStartupCriticalKeys(
  native: RustShellStoreNative,
  kvAdapter: RustShellKvAdapter,
): Promise<string | null> {
  const guard = await captureNativeReadGuard(native);
  if (!guard.ok) return guard.reason;
  await kvAdapter.hydratePrefix("resume-retired:");
  await kvAdapter.hydrateKeys(PRIORITY_HOT_SHELL_KV_KEYS);
  return verifyNativeReadGuard(native, guard.generation);
}

/**
 * Safely migrates legacy `goat-hot-shell.db` KV rows and shell baselines into Rust
 * `goat2-client-cache` once, hydrates startup-critical keys + authoritative retirement markers,
 * commits any concurrent overlay writes atomically with the migration sentinel, installs
 * `kvAdapter.kv`, and closes the legacy `expo-sqlite` handle.
 */
export async function migrateLegacyHotShellToRust(
  options: MigrateLegacyHotShellOptions,
): Promise<LegacyHotShellMigrationResult> {
  const { native, kvAdapter, cardSync } = options;
  const nowMs = options.nowMs ?? (() => Date.now());
  const installDefault = options.installDefaultBackend ?? true;

  const overlay = installDefault ? beginRustHotShellMigrationOverlay() : null;
  const retryingAfterPostSentinelDeferral = overlay?.sentinelCommitted === true;
  let customLegacyDb: SyncSqliteDatabaseLike | null = null;
  let openedSingletonLegacyTemporarily = false;
  let legacyDbForMarker: SyncSqliteDatabaseLike | null = null;
  let sentinelCommitted = false;

  const commitLateOverlayAndFinish = async (
    migratedNow: number,
  ): Promise<string | null> => {
    if (!installDefault || overlay === null) {
      if (customLegacyDb !== null) {
        markLegacyDbMigratedBestEffort(customLegacyDb, migratedNow);
        closeDatabaseBestEffort(customLegacyDb);
        customLegacyDb = null;
      }
      return null;
    }
    markLegacyDbMigratedBestEffort(legacyDbForMarker, migratedNow);
    const { lateClearedAll, lateEntries, lateDraftUpdates } = completeRustHotShellBackendInstall(
      kvAdapter.kv,
      overlay,
      { syncDurable: false },
    );
    if (customLegacyDb !== null) {
      closeDatabaseBestEffort(customLegacyDb);
      customLegacyDb = null;
    }
    if (lateClearedAll) {
      const clearOutcome = await kvAdapter.clearAllAsync();
      for (const [key, value] of lateEntries) {
        if (value === null) kvAdapter.kv.deleteKeySync(key);
        else kvAdapter.kv.setStringSync(key, value);
      }
      flushScheduledHotShellDraftsToActiveStore(lateDraftUpdates);
      notifyHotShellBackendInstalled();
      if (clearOutcome.status !== "saved") return clearOutcome.reason;
    }
    // `completeRustHotShellBackendInstall` already applied late writes & merged overlapping drafts
    // synchronously into `kvAdapter.kv` (L0 + `pending` queue); drain best-effort now so committed
    // rows reach SQLite before returning while any deferral stays safely queued for `flushPending()`.
    await kvAdapter.drainInFlight();
    return null;
  };

  try {
    const startGuard = await captureNativeReadGuard(native);
    if (!startGuard.ok) {
      // Preserve `overlay` across pre-sentinel deferrals (e.g. Launch #2 starting paused) so
      // drafts and writes flushed before foreground resume are captured and merged cleanly.
      return { status: "deferred", reason: startGuard.reason, imported: 0, skipped: 0 };
    }
    const sentinel = await native.getKv(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY, null);
    const sentinelCheck = await verifyNativeReadGuard(native, startGuard.generation);
    if (sentinelCheck !== null) {
      return { status: "deferred", reason: sentinelCheck, imported: 0, skipped: 0 };
    }

    if (sentinel !== null) {
      sentinelCommitted = true;
      if (overlay !== null) overlay.sentinelCommitted = true;
      const hydrateErr = await hydrateStartupCriticalKeys(native, kvAdapter);
      if (hydrateErr !== null) {
        // Keep `overlay` preserved across repeated deferrals so late writes/drafts survive!
        return { status: "deferred", reason: hydrateErr, imported: 0, skipped: 0 };
      }
      // Mark legacy SQLite migrated if this is a post-sentinel retry or the singleton still holds
      // an unmarked legacy handle (so Launch #2 never reopens stale Pen latches, while a normal
      // already-migrated Launch #2 never re-opens `goat-hot-shell.db`).
      if (legacyDbForMarker === null && (retryingAfterPostSentinelDeferral || isLegacyHotShellOwnedBySingleton())) {
        try {
          if (options.openLegacyDb !== undefined) {
            customLegacyDb = options.openLegacyDb();
            legacyDbForMarker = customLegacyDb;
          } else {
            const opened = openLegacyHotShellSqliteForMigration();
            if (opened.status === "opened") {
              legacyDbForMarker = opened.db;
              openedSingletonLegacyTemporarily = !opened.reusedSingleton;
            }
          }
        } catch {
          // Non-fatal: sentinel is already committed; best-effort marker only.
        }
      }
      await commitLateOverlayAndFinish(nowMs());
      return { status: "already-migrated", imported: 0, skipped: 0 };
    }

    let legacyDb: SyncSqliteDatabaseLike | null = null;
    if (options.openLegacyDb !== undefined) {
      customLegacyDb = options.openLegacyDb();
      legacyDb = customLegacyDb;
    } else {
      const opened = openLegacyHotShellSqliteForMigration();
      if (opened.status === "opened") {
        legacyDb = opened.db;
        openedSingletonLegacyTemporarily = !opened.reusedSingleton;
      }
    }
    legacyDbForMarker = legacyDb;

    let imported = 0;
    let skipped = 0;

    // Track previously staged keys (from an earlier interrupted migration attempt) so deleted
    // legacy keys are removed on retry and updated legacy keys overwrite stale version=1 rows.
    const stagingRow = await native.getKv(RUST_SHELL_LEGACY_STAGING_KEY, null);
    const stagingCheck = await verifyNativeReadGuard(native, startGuard.generation);
    if (stagingCheck !== null) {
      if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
      return { status: "deferred", reason: stagingCheck, imported: 0, skipped: 0 };
    }
    const previouslyStagedKeys = decodeStagingKeys(stagingRow?.value ?? null);
    const stagedKeys = new Set<string>(previouslyStagedKeys);
    const seenLegacyKeys = new Set<string>();
    const legacyShellEnvIds = new Set<string>();

    if (legacyDb !== null && hasLegacyHotShellTable(legacyDb)) {
      let afterKey: string | null = null;
      while (true) {
        const page = readLegacyPage(legacyDb, afterKey, LEGACY_READ_PAGE_SIZE);
        if (page.length === 0) break;

        const candidates: Array<RustShellKvEntry> = [];
        for (const row of page) {
          if (typeof row.key !== "string" || typeof row.value !== "string" || row.key.length === 0) {
            skipped += 1;
            continue;
          }
          if (
            LEGACY_HOT_SHELL_RETIRED_KEYS.has(row.key) ||
            row.key === LEGACY_DB_MIGRATED_MARKER_KEY ||
            row.key === RUST_SHELL_LEGACY_STAGING_KEY
          ) {
            skipped += 1;
            continue;
          }

          // Collect legacy shell baselines/cold-indexes (`goat2:shell-index:<env>` + chunks,
          // `goat2:shell-baseline:<env>`, `goat2:shell-cursor:<env>`) for native Rust card+manifest conversion.
          if (cardSync !== undefined && isLegacyShellIndexOrBaselineKey(row.key)) {
            if (row.key.startsWith(LEGACY_SHELL_COLD_HEADER_PREFIX)) {
              const rest = row.key.slice(LEGACY_SHELL_COLD_HEADER_PREFIX.length);
              if (rest.length > 0 && isShellColdIndexHeaderValue(row.value)) {
                legacyShellEnvIds.add(rest);
              }
            } else if (row.key.startsWith(LEGACY_SHELL_BASELINE_PREFIX)) {
              const envId = row.key.slice(LEGACY_SHELL_BASELINE_PREFIX.length);
              if (envId.length > 0) legacyShellEnvIds.add(envId);
            }
            skipped += 1;
            continue;
          }

          const keyBytes = utf8ByteLength(row.key);
          const valueBytes = utf8ByteLength(row.value);
          if (keyBytes > MAX_RUST_KV_KEY_BYTES || valueBytes > MAX_RUST_KV_VALUE_BYTES) {
            if (!isDisposableCacheKvKey(row.key)) {
              // Never silently abandon oversized durable user metadata/latches!
              if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay, { force: true });
              return {
                status: "blocked",
                reason: "oversized-durable-entry",
                key: row.key,
                imported,
                skipped,
              };
            }
            skipped += 1;
            continue;
          }

          seenLegacyKeys.add(row.key);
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
          const readGuard = await captureNativeReadGuard(native);
          if (!readGuard.ok) {
            if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
            return { status: "deferred", reason: readGuard.reason, imported, skipped };
          }
          const existingRows = await native.getKvBatch(
            candidates.map((entry) => entry.key),
            null,
          );
          const readErr = await verifyNativeReadGuard(native, readGuard.generation);
          if (readErr !== null) {
            if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
            return { status: "deferred", reason: readErr, imported, skipped };
          }
          const existingByKey = new Map(existingRows.map((entry) => [entry.key, entry]));
          const toWrite: Array<RustShellKvEntry> = [];
          for (const entry of candidates) {
            const existing = existingByKey.get(entry.key);
            if (existing === undefined) {
              toWrite.push(entry);
            } else if (existing.version === 1) {
              // Earlier incomplete migration staged this row; refresh if legacy value/timestamp changed.
              if (existing.value !== entry.value || existing.updatedAtMs !== entry.updatedAtMs) {
                toWrite.push(entry);
              } else {
                stagedKeys.add(entry.key);
                skipped += 1;
              }
            } else {
              // Independently committed steady-state Rust row (version >= 2): preserve Rust value.
              skipped += 1;
            }
          }

          let chunk: Array<RustShellKvEntry> = [];
          let chunkBytes = 0;
          const flushChunk = async (): Promise<string | null> => {
            if (chunk.length === 0) return null;
            const batch = chunk;
            chunk = [];
            chunkBytes = 0;
            for (const e of batch) stagedKeys.add(e.key);
            const stagingEntry: RustShellKvEntry = {
              key: RUST_SHELL_LEGACY_STAGING_KEY,
              value: JSON.stringify([...stagedKeys]),
              version: 1,
              updatedAtMs: nowMs(),
              expiresAtMs: null,
            };
            const outcome = await native.syncShellDelta([], [], [...batch, stagingEntry], [], true);
            if (outcome.status !== "saved") {
              return outcome.reason;
            }
            imported += batch.length;
            return null;
          };

          for (const entry of toWrite) {
            const entryBytes = utf8ByteLength(entry.key) + utf8ByteLength(entry.value);
            if (
              chunk.length >= RUST_SHELL_MAX_KV_OPS_PER_TX - 1 ||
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

      // Convert validated legacy shell cursor+baseline pairs into native Rust shell_cards + manifests.
      if (cardSync !== undefined && legacyShellEnvIds.size > 0) {
        const legacyView = createReadOnlyLegacyKvView(legacyDb);
        const memo = createShellColdIndexMemo();
        for (const envId of legacyShellEnvIds) {
          let baseline: {
            readonly cursor: unknown;
            readonly cards: ReadonlyArray<Record<string, unknown>>;
            readonly inbox?: ReadonlyArray<Record<string, unknown>>;
          } | null = null;
          const compact = readShellColdIndex(legacyView, envId, memo);
          if (compact.status === "ok" && isValidLegacyCursor(compact.baseline.cursor)) {
            baseline = compact.baseline;
          } else {
            const rawLegacy = legacyView.getStringSync(`${LEGACY_SHELL_BASELINE_PREFIX}${envId}`);
            if (rawLegacy !== null) baseline = parseLegacyShellBaseline(rawLegacy);
          }
          if (baseline === null) continue;
          const migrated = await writeShellColdIndexOrRustDelta(
            legacyView,
            envId,
            baseline,
            memo,
            { cardSync },
            { essential: true, nowMs: nowMs() },
          );
          if (migrated.backend === "rust" && migrated.outcome.status !== "saved") {
            if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
            return {
              status: "deferred",
              reason: migrated.outcome.reason,
              imported,
              skipped,
            };
          }
        }
      }
    }

    // Any key staged by an earlier interrupted migration that was subsequently deleted in legacy DB:
    // ONLY delete if the current Rust row is still a migration-staged row (`version <= 1`), NEVER
    // deleting a newer steady-state Rust write (`version >= 2`, e.g. updated catalog or latch).
    const candidateStaleKeys: Array<string> = [];
    for (const prevKey of previouslyStagedKeys) {
      if (!seenLegacyKeys.has(prevKey)) {
        candidateStaleKeys.push(prevKey);
      }
    }
    const staleStagedDeletes: Array<string> = [];
    if (candidateStaleKeys.length > 0) {
      const existingStale = await native.getKvBatch(candidateStaleKeys, null);
      const staleCheck = await verifyNativeReadGuard(native, startGuard.generation);
      if (staleCheck !== null) {
        if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
        return { status: "deferred", reason: staleCheck, imported, skipped };
      }
      for (const entry of existingStale) {
        if (entry.version <= 1) {
          staleStagedDeletes.push(entry.key);
        }
      }
    }

    // Non-destructively peek concurrent overlay mutations + scheduled composer drafts and commit
    // them ATOMICALLY in the same `syncShellDelta` tx as the completion sentinel; only consume them
    // after `finalOutcome.status === "saved"` so a deferred sentinel NEVER drops a draft!
    const ts = nowMs();
    const peekedOverlay =
      overlay !== null
        ? peekRustHotShellMigrationOverlay(overlay)
        : {
            clearedAll: false,
            entries: [],
            rawWrites: [],
            draftUpdatesSnapshot: [],
            draftSnapshot: [],
          };
    if (peekedOverlay.clearedAll) {
      const clearOutcome = await kvAdapter.clearAllAsync();
      if (clearOutcome.status !== "saved") {
        if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
        return { status: "deferred", reason: clearOutcome.reason, imported, skipped };
      }
    }

    const overlayPuts: Array<RustShellKvEntry> = [];
    const overlayPutKeys = new Set<string>();
    for (const [key, value] of peekedOverlay.entries) {
      if (value !== null) {
        overlayPutKeys.add(key);
        overlayPuts.push({
          key,
          value,
          version: 2,
          updatedAtMs: ts,
          expiresAtMs: null,
        });
      }
    }
    // Never allow a stale staging tombstone to delete a key being concurrently written in `overlayPuts`
    // (Rust `sync_shell_delta` applies KV puts before KV deletes).
    const overlayDeletes: Array<string> = [
      ...staleStagedDeletes.filter((k) => !overlayPutKeys.has(k)),
      RUST_SHELL_LEGACY_STAGING_KEY,
    ];
    for (const [key, value] of peekedOverlay.entries) {
      if (value === null) {
        overlayDeletes.push(key);
      }
    }

    const sentinelEntry: RustShellKvEntry = {
      key: LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY,
      value: JSON.stringify({
        v: 1,
        migratedAtMs: ts,
        importedCount: imported,
        skippedCount: skipped,
      }),
      version: 2,
      updatedAtMs: ts,
      expiresAtMs: null,
    };

    // If overlay exceeds a single tx, commit leading chunks before the final atomic sentinel tx.
    const maxPutsInFinalTx = Math.max(1, RUST_SHELL_MAX_KV_OPS_PER_TX - 1);
    for (let i = 0; i + maxPutsInFinalTx < overlayPuts.length; i += maxPutsInFinalTx) {
      const chunk = overlayPuts.slice(i, i + maxPutsInFinalTx);
      const outcome = await native.syncShellDelta([], [], chunk, [], true);
      if (outcome.status !== "saved") {
        if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
        return { status: "deferred", reason: outcome.reason, imported, skipped };
      }
    }
    const tailOffset =
      overlayPuts.length > maxPutsInFinalTx
        ? Math.floor((overlayPuts.length - 1) / maxPutsInFinalTx) * maxPutsInFinalTx
        : 0;
    const finalPuts = [...overlayPuts.slice(tailOffset), sentinelEntry];
    const finalOutcome = await native.syncShellDelta([], [], finalPuts, overlayDeletes, true);
    if (finalOutcome.status !== "saved") {
      if (overlay !== null) cancelRustHotShellMigrationOverlay(overlay);
      return { status: "deferred", reason: finalOutcome.reason, imported, skipped };
    }
    sentinelCommitted = true;
    // Mark legacy DB migrated immediately once sentinel commits so even a crash or hydration
    // deferral before backend swap cannot let Launch #2 reopen stale legacy latches.
    markLegacyDbMigratedBestEffort(legacyDbForMarker, ts);
    if (overlay !== null) {
      commitRustHotShellMigrationOverlay(overlay, peekedOverlay);
    }

    // Hydrate targeted startup keys + authoritative retirement markers, seed committed overlay keys
    // BEFORE swapping so overlapping Draft B merges on top of committed Draft A and listeners read
    // the full snapshot immediately. On post-sentinel deferral, keep `overlay` preserved for retry!
    const hydrateErr = await hydrateStartupCriticalKeys(native, kvAdapter);
    if (hydrateErr !== null) {
      return { status: "deferred", reason: hydrateErr, imported, skipped };
    }
    kvAdapter.seedCommittedEntries(peekedOverlay.entries);
    const lateErr = await commitLateOverlayAndFinish(ts);
    if (lateErr !== null) {
      return { status: "deferred", reason: lateErr, imported, skipped };
    }

    return { status: "migrated", imported, skipped };
  } catch (cause) {
    // Only cancel when not post-sentinel AND not inside a retryable bootstrap (`rustHotShellBootstrapPending`).
    if (overlay !== null && !sentinelCommitted) cancelRustHotShellMigrationOverlay(overlay);
    throw cause;
  } finally {
    if (customLegacyDb !== null) {
      closeDatabaseBestEffort(customLegacyDb);
    }
    if (openedSingletonLegacyTemporarily && !isLegacyHotShellOwnedBySingleton()) {
      closeLegacyHotShellSqliteHandle();
    }
  }
}
