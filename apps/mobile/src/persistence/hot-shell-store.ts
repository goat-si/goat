import type { EnvironmentId } from "@goat2/contracts";
import { utf8ByteLength as sharedUtf8ByteLength } from "@goat2/client";
import {
  HOT_SHELL_AUTO_VACUUM_CONVERSION_MIN_FREE_BYTES,
  HOT_SHELL_JOURNAL_SIZE_LIMIT_BYTES,
  HOT_SHELL_KV_MAX_BYTES,
  createMemoryKvBackend,
  createSqliteSyncKvBackend,
} from "./hotShellSqliteBackend";

export {
  HOT_SHELL_AUTO_VACUUM_CONVERSION_MIN_FREE_BYTES,
  HOT_SHELL_JOURNAL_SIZE_LIMIT_BYTES,
  HOT_SHELL_KV_MAX_BYTES,
  createMemoryKvBackend,
  createSqliteSyncKvBackend,
};
export { planHotShellEviction, type HotShellEvictionCandidate } from "./hot-shell-eviction";

export const HOT_SHELL_SCHEMA_VERSION = 1 as const;
export const HOT_SHELL_MAX_BYTES = 256 * 1024;
export const HOT_SHELL_MAX_MACHINES = 30;
export const HOT_SHELL_MAX_CARDS = 50;
export const HOT_SHELL_DATABASE_NAME = "goat-hot-shell.db";
export const HOT_SHELL_SNAPSHOT_KEY = "hot-shell:v1";
export const LEGACY_DB_MIGRATED_MARKER_KEY = "goat2:legacy-migrated-to-rust:v1";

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
  readonly getStringAsync?: (key: string) => Promise<string | null>;
  readonly setStringAsync?: (key: string, value: string) => Promise<void>;
  readonly deleteKeyAsync?: (key: string) => Promise<void>;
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
  readonly getAllSync?: <T>(
    sql: string,
    ...params: ReadonlyArray<string | number>
  ) => ReadonlyArray<T>;
  readonly runSync: (sql: string, ...params: ReadonlyArray<string | number>) => unknown;
  readonly runAsync?: (sql: string, ...params: ReadonlyArray<string | number>) => Promise<unknown>;
  readonly closeSync?: () => void;
  readonly closeAsync?: () => Promise<void>;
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
  readonly invalidateSnapshotCache?: () => void;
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

let legacyExpoDbHandle: SyncSqliteDatabaseLike | null = null;
let legacyExpoDbOwnedBySingleton = false;

export type LegacyHotShellOpenResult =
  | { readonly status: "opened"; readonly db: SyncSqliteDatabaseLike; readonly reusedSingleton: boolean }
  | { readonly status: "unavailable" };

function resolveExpoSqliteModule(): {
  readonly openDatabaseSync?: (name: string) => SyncSqliteDatabaseLike;
} | null {
  if (typeof require !== "function") return null;
  try {
    const sqliteModule = require("expo-sqlite") as {
      readonly openDatabaseSync?: (name: string) => SyncSqliteDatabaseLike;
    };
    return typeof sqliteModule?.openDatabaseSync === "function" ? sqliteModule : null;
  } catch (err) {
    // Only treat missing native module (Node/Web/tests) as unavailable; surface real runtime errors.
    const code = (err as { readonly code?: unknown } | null)?.code;
    if (code === "MODULE_NOT_FOUND" || code === "ERR_MODULE_NOT_FOUND") return null;
    return null;
  }
}

/**
 * Opens `goat-hot-shell.db` for one-time migration. Distinguishes confirmed absence of `expo-sqlite`
 * (`unavailable`) from real SQLite open failures (which propagate so migration never commits a false sentinel).
 */
export function openLegacyHotShellSqliteForMigration(): LegacyHotShellOpenResult {
  if (legacyExpoDbHandle !== null) {
    return { status: "opened", db: legacyExpoDbHandle, reusedSingleton: legacyExpoDbOwnedBySingleton };
  }
  const sqliteModule = resolveExpoSqliteModule();
  if (sqliteModule === null || typeof sqliteModule.openDatabaseSync !== "function") {
    return { status: "unavailable" };
  }
  // Propagate real SQLite open errors (SQLITE_BUSY, I/O, permission) instead of swallowing into null.
  const db = sqliteModule.openDatabaseSync(HOT_SHELL_DATABASE_NAME);
  legacyExpoDbHandle = db;
  legacyExpoDbOwnedBySingleton = false;
  return { status: "opened", db, reusedSingleton: false };
}

/** Returns true if the legacy `expo-sqlite` handle is currently open and backs the active singleton. */
export function isLegacyHotShellOwnedBySingleton(): boolean {
  return legacyExpoDbHandle !== null && legacyExpoDbOwnedBySingleton;
}

/** Closes any opened legacy `goat-hot-shell.db` handle; retains on error for retry. */
export function closeLegacyHotShellSqliteHandle(options?: { readonly force?: boolean }): boolean {
  const db = legacyExpoDbHandle;
  if (db === null) return true;
  if (legacyExpoDbOwnedBySingleton && options?.force !== true) return false;
  try {
    if (typeof db.closeSync === "function") db.closeSync();
    else if (typeof db.closeAsync === "function") void db.closeAsync().catch(() => undefined);
    legacyExpoDbHandle = null;
    legacyExpoDbOwnedBySingleton = false;
    return true;
  } catch { return false; }
}

function tryOpenExpoSqliteSyncBackend(): HotShellKvStore | null {
  const sqliteModule = resolveExpoSqliteModule();
  if (sqliteModule === null || typeof sqliteModule.openDatabaseSync !== "function") return null;
  try {
    const db = legacyExpoDbHandle ?? sqliteModule.openDatabaseSync(HOT_SHELL_DATABASE_NAME);
    legacyExpoDbHandle = db;
    try {
      const table = db.getFirstSync<{ readonly name?: string }>(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'hot_shell_kv'",
      );
      if (table?.name === "hot_shell_kv") {
        const marker = db.getFirstSync<{ readonly value?: string }>(
          "SELECT value FROM hot_shell_kv WHERE key = ?",
          LEGACY_DB_MIGRATED_MARKER_KEY,
        );
        if (marker !== null) {
          closeLegacyHotShellSqliteHandle({ force: true });
          return null;
        }
      }
    } catch { /* proceed */ }
    const backend = createSqliteSyncKvBackend(db);
    legacyExpoDbOwnedBySingleton = true;
    return backend;
  } catch {
    closeLegacyHotShellSqliteHandle({ force: true });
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
    invalidateSnapshotCache: () => {
      cachedSnapshot = undefined;
    },
  };
}

let singletonStore: HotShellStore | null = null;
let singletonDurable = false;
let rustHotShellActive = false;
let rustHotShellBootstrapPending = false;
let rustHotShellBootstrapFn: (() => Promise<boolean>) | null = null;
let rustHotShellBootstrapPromise: Promise<boolean> | null = null;

export interface HotShellMigrationOverlay {
  clearedAll: boolean;
  sentinelCommitted: boolean;
  readonly writes: Map<string, string | null>;
  /** Per-key composer draft deltas captured while migration/hydration is in flight (merged on top of hydrated Rust snapshot). */
  readonly draftUpdates: Map<string, string>;
}

let activeMigrationOverlay: HotShellMigrationOverlay | null = null;
let suppressHotShellOverlayWrite = false;

function recordOverlayWrite(key: string, value: string | null): void {
  if (activeMigrationOverlay === null) return;
  if (key === HOT_SHELL_SNAPSHOT_KEY) {
    if (suppressHotShellOverlayWrite) return;
    // An explicit full-snapshot write or clear supersedes earlier draft-only deltas.
    activeMigrationOverlay.draftUpdates.clear();
  }
  activeMigrationOverlay.writes.set(key, value);
}

function recordOverlayClear(): void {
  if (activeMigrationOverlay === null) return;
  activeMigrationOverlay.clearedAll = true;
  activeMigrationOverlay.writes.clear();
  activeMigrationOverlay.draftUpdates.clear();
}

function wrapWithMigrationOverlay(backend: HotShellKvStore): HotShellKvStore {
  return {
    getStringSync: (key) => backend.getStringSync(key),
    setStringSync: (key, value) => {
      recordOverlayWrite(key, value);
      backend.setStringSync(key, value);
    },
    deleteKeySync: (key) => {
      recordOverlayWrite(key, null);
      backend.deleteKeySync(key);
    },
    clearAllSync: () => {
      recordOverlayClear();
      backend.clearAllSync();
    },
    getStringAsync: async (key) =>
      backend.getStringAsync !== undefined ? backend.getStringAsync(key) : backend.getStringSync(key),
    setStringAsync: async (key, value) => {
      recordOverlayWrite(key, value);
      if (backend.setStringAsync !== undefined) {
        await backend.setStringAsync(key, value);
        return;
      }
      if (backend.flushBatchAsync !== undefined) {
        await backend.flushBatchAsync([[key, value]]);
        return;
      }
      backend.setStringSync(key, value);
    },
    deleteKeyAsync: async (key) => {
      recordOverlayWrite(key, null);
      if (backend.deleteKeyAsync !== undefined) {
        await backend.deleteKeyAsync(key);
        return;
      }
      if (backend.flushBatchAsync !== undefined) {
        await backend.flushBatchAsync([[key, null]]);
        return;
      }
      backend.deleteKeySync(key);
    },
    flushBatchSync: (entries) => {
      for (const [key, value] of entries) recordOverlayWrite(key, value);
      if (backend.flushBatchSync !== undefined) {
        backend.flushBatchSync(entries);
        return;
      }
      for (const [key, value] of entries) {
        if (value === null) backend.deleteKeySync(key);
        else backend.setStringSync(key, value);
      }
    },
    flushBatchAsync: async (entries) => {
      for (const [key, value] of entries) recordOverlayWrite(key, value);
      if (backend.flushBatchAsync !== undefined) {
        await backend.flushBatchAsync(entries);
        return;
      }
      for (const [key, value] of entries) {
        if (value === null) backend.deleteKeySync(key);
        else backend.setStringSync(key, value);
      }
    },
  };
}

function getDefaultHotShellStore(): HotShellStore {
  if (singletonStore === null) {
    const sqliteBackend = tryOpenExpoSqliteSyncBackend();
    singletonDurable = sqliteBackend !== null;
    singletonStore = createHotShellStore(
      wrapWithMigrationOverlay(sqliteBackend ?? createMemoryKvBackend()),
    );
  }
  return singletonStore;
}

/**
 * Returns true when synchronous `setStringSync` writes commit durably to disk (`expo-sqlite` or
 * explicit test override). Async callers (`catalog-store.ts`, `keptSummaryPersistence.ts`) should
 * check `isDurableHotShellStorageAvailable() || isRustHotShellBackendActive()` after awaiting
 * `waitForRustHotShellReady()` so synchronous crash-latch callers are never misled by async queues.
 */
export function isDurableHotShellStorageAvailable(): boolean {
  getDefaultHotShellStore();
  return singletonDurable;
}

/** Returns true once steady-state `defaultHotShellKvStore` reads/writes are routed to Rust `goat2-client-cache`. */
export function isRustHotShellBackendActive(): boolean {
  return rustHotShellActive;
}

/** Tracks whether native Rust shell hydration is pending/deferred so startup crash guards never fail-open early. */
export function setRustHotShellBootstrapPending(pending: boolean): void {
  rustHotShellBootstrapPending = pending;
}

export function isRustHotShellBootstrapPending(): boolean {
  return rustHotShellBootstrapPending;
}

/** Registers the single-flight Rust hot-shell bootstrap (called once by `runtime.ts`). */
export function registerRustHotShellBootstrap(bootstrap: () => Promise<boolean>): void {
  rustHotShellBootstrapFn = bootstrap;
  rustHotShellBootstrapPromise = null;
}

/**
 * Awaits the single-flight Rust hot-shell migration/hydration when registered (returns `false`
 * immediately in unit-test or unlinked environments with no native Rust shell store).
 */
export function waitForRustHotShellReady(): Promise<boolean> {
  if (rustHotShellActive) return Promise.resolve(true);
  if (rustHotShellBootstrapFn === null) return Promise.resolve(false);
  if (rustHotShellBootstrapPromise !== null) return rustHotShellBootstrapPromise;
  const run = rustHotShellBootstrapFn()
    .then((ready) => {
      if (!ready && rustHotShellBootstrapPromise === run) {
        rustHotShellBootstrapPromise = null;
      }
      return ready;
    })
    .catch(() => {
      if (rustHotShellBootstrapPromise === run) {
        rustHotShellBootstrapPromise = null;
      }
      return false;
    });
  rustHotShellBootstrapPromise = run;
  return run;
}

export const defaultHotShellKvStore: HotShellKvStore = {
  getStringSync: (key) => getDefaultHotShellStore().kv.getStringSync(key),
  setStringSync: (key, value) => getDefaultHotShellStore().kv.setStringSync(key, value),
  deleteKeySync: (key) => getDefaultHotShellStore().kv.deleteKeySync(key),
  clearAllSync: () => getDefaultHotShellStore().kv.clearAllSync(),
  getStringAsync: async (key) => {
    const kv = getDefaultHotShellStore().kv;
    return kv.getStringAsync !== undefined ? kv.getStringAsync(key) : kv.getStringSync(key);
  },
  setStringAsync: async (key, value) => {
    const kv = getDefaultHotShellStore().kv;
    if (kv.setStringAsync !== undefined) {
      await kv.setStringAsync(key, value);
      return;
    }
    if (kv.flushBatchAsync !== undefined) {
      await kv.flushBatchAsync([[key, value]]);
      return;
    }
    kv.setStringSync(key, value);
  },
  deleteKeyAsync: async (key) => {
    const kv = getDefaultHotShellStore().kv;
    if (kv.deleteKeyAsync !== undefined) {
      await kv.deleteKeyAsync(key);
      return;
    }
    if (kv.flushBatchAsync !== undefined) {
      await kv.flushBatchAsync([[key, null]]);
      return;
    }
    kv.deleteKeySync(key);
  },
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

function buildUpdatedHotShellDraftSnapshot(
  updates: ReadonlyArray<readonly [string, string]>,
): HotShellSnapshot {
  const existing = readHotShellSnapshotSync();
  const nextDrafts: Record<string, string> = { ...existing?.composerDrafts };
  for (const [key, value] of updates) {
    if (value.length === 0) delete nextDrafts[key];
    else nextDrafts[key] = value;
  }
  return existing
    ? { ...existing, savedAt: Date.now(), composerDrafts: nextDrafts }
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

/** Folds every waiting draft update (and this one, when given) into the next snapshot. */
function takeUpdatedHotShellDraftSnapshot(draftKey?: string, text?: string): HotShellSnapshot {
  if (draftKey !== undefined && text !== undefined) pendingComposerDraftWrites.set(draftKey, text);
  cancelPendingComposerDraftTimer();
  const updates = [...pendingComposerDraftWrites];
  pendingComposerDraftWrites.clear();
  if (activeMigrationOverlay !== null) {
    for (const [key, value] of updates) activeMigrationOverlay.draftUpdates.set(key, value);
  }
  return buildUpdatedHotShellDraftSnapshot(updates);
}

/** Synchronously updates a single composer draft entry inside the L1 hot-shell snapshot. */
export function updateHotShellComposerDraftSync(draftKey: string, text: string): HotShellWriteResult {
  const snap = takeUpdatedHotShellDraftSnapshot(draftKey, text);
  suppressHotShellOverlayWrite = true;
  try {
    return writeHotShellSnapshotSync(snap);
  } finally {
    suppressHotShellOverlayWrite = false;
  }
}

/** Updates a single composer draft entry in memory immediately and writes asynchronously. */
export function updateHotShellComposerDraftAsync(draftKey: string, text: string): Promise<HotShellWriteResult> {
  const snap = takeUpdatedHotShellDraftSnapshot(draftKey, text);
  suppressHotShellOverlayWrite = true;
  try {
    return writeHotShellSnapshotAsync(snap);
  } finally {
    suppressHotShellOverlayWrite = false;
  }
}

/** Records a composer draft and writes once typing pauses for HOT_SHELL_DRAFT_WRITE_DELAY_MS. */
export function scheduleHotShellComposerDraftWrite(draftKey: string, text: string): void {
  pendingComposerDraftWrites.set(draftKey, text);
  if (pendingComposerDraftTimer !== null) clearTimeout(pendingComposerDraftTimer);
  pendingComposerDraftTimer = setTimeout(() => { void flushHotShellComposerDraftWrites(); }, HOT_SHELL_DRAFT_WRITE_DELAY_MS);
}

/** Writes every scheduled composer draft now, in one snapshot write; null when none wait. */
export function flushHotShellComposerDraftWrites(): Promise<HotShellWriteResult | null> {
  if (pendingComposerDraftWrites.size === 0) {
    cancelPendingComposerDraftTimer();
    return Promise.resolve(null);
  }
  const snap = takeUpdatedHotShellDraftSnapshot();
  suppressHotShellOverlayWrite = true;
  try {
    return writeHotShellSnapshotAsync(snap);
  } finally {
    suppressHotShellOverlayWrite = false;
  }
}

export const CATALOG_METADATA_KEY = "goat.catalog.metadata.v2";

/** Synchronously reads the persisted Hub environment ID from local catalog metadata (0 awaits). */
export function readStoredHubEnvironmentIdSync(localStore: HotShellKvStore = defaultHotShellKvStore): EnvironmentId | null {
  try {
    const raw = localStore.getStringSync(CATALOG_METADATA_KEY);
    if (raw === null || raw.trim() === "") return null;
    const parsedEnvelope = JSON.parse(raw) as unknown;
    if (!isRecord(parsedEnvelope) || parsedEnvelope.schemaVersion !== 2 || typeof parsedEnvelope.metadataDocumentRaw !== "string") return null;
    const parsedDoc = JSON.parse(parsedEnvelope.metadataDocumentRaw) as unknown;
    if (!isRecord(parsedDoc) || !isRecord(parsedDoc.hub)) return null;
    const environmentId = parsedDoc.hub.environmentId;
    return typeof environmentId === "string" && environmentId.length > 0 ? (environmentId as EnvironmentId) : null;
  } catch { return null; }
}

export function clearHotShellSnapshotSync(): void {
  getDefaultHotShellStore().clearHotShellSnapshotSync();
}

/** Invalidates the singleton's decoded L0 snapshot cache (called during global cache clears). */
export function invalidateHotShellSnapshotCache(): void {
  cancelPendingComposerDraftTimer();
  pendingComposerDraftWrites.clear();
  singletonStore?.invalidateSnapshotCache?.();
}

/**
 * Folds any debounced `scheduleHotShellComposerDraftWrite` updates into `hot-shell:v1` synchronously
 * so an active migration overlay captures them before committing the migration sentinel.
 */
/** Flushes any pending scheduled/captured composer draft deltas directly onto the active store. */
export function flushScheduledHotShellDraftsToActiveStore(
  extraDrafts: ReadonlyArray<readonly [string, string]> = [],
): void {
  const merged = new Map<string, string>(extraDrafts);
  if (pendingComposerDraftWrites.size > 0) {
    cancelPendingComposerDraftTimer();
    for (const [k, v] of pendingComposerDraftWrites) merged.set(k, v);
    pendingComposerDraftWrites.clear();
  }
  if (merged.size === 0) return;
  writeHotShellSnapshotSync(buildUpdatedHotShellDraftSnapshot([...merged.entries()]));
}

const hotShellStoreResetHooks = new Set<() => void>();
const hotShellBackendInstalledHooks = new Set<() => void>();

export function registerHotShellStoreResetHook(hook: () => void): () => void {
  hotShellStoreResetHooks.add(hook);
  return () => { hotShellStoreResetHooks.delete(hook); };
}

export function registerHotShellBackendInstalledHook(hook: () => void): () => void {
  hotShellBackendInstalledHooks.add(hook);
  return () => { hotShellBackendInstalledHooks.delete(hook); };
}

export function notifyHotShellBackendInstalled(): void {
  for (const hook of hotShellBackendInstalledHooks) {
    try { hook(); } catch { /* best-effort */ }
  }
}

export function resetHotShellStoreForTests(
  kv?: HotShellKvStore,
  options?: { readonly durable?: boolean },
): HotShellStore {
  closeLegacyHotShellSqliteHandle({ force: true });
  activeMigrationOverlay = null;
  rustHotShellActive = false;
  rustHotShellBootstrapPending = false;
  rustHotShellBootstrapFn = null;
  rustHotShellBootstrapPromise = null;
  singletonDurable = options?.durable ?? false;
  singletonStore = createHotShellStore(wrapWithMigrationOverlay(kv ?? createMemoryKvBackend()));
  cancelPendingComposerDraftTimer();
  pendingComposerDraftWrites.clear();
  for (const hook of hotShellStoreResetHooks) {
    try { hook(); } catch { /* best-effort */ }
  }
  return singletonStore;
}

/** Begins (or reuses a preserved post-sentinel) overlay recording concurrent writes during migration. */
export function beginRustHotShellMigrationOverlay(): HotShellMigrationOverlay {
  if (activeMigrationOverlay !== null) return activeMigrationOverlay;
  const overlay: HotShellMigrationOverlay = {
    clearedAll: false,
    sentinelCommitted: false,
    writes: new Map(),
    draftUpdates: new Map(),
  };
  activeMigrationOverlay = overlay;
  return overlay;
}

export interface HotShellMigrationOverlaySnapshot {
  readonly clearedAll: boolean;
  readonly entries: ReadonlyArray<readonly [string, string | null]>;
  readonly rawWrites: ReadonlyArray<readonly [string, string | null]>;
  readonly draftUpdatesSnapshot: ReadonlyArray<readonly [string, string]>;
  readonly draftSnapshot: ReadonlyArray<readonly [string, string]>;
}

/** Non-destructively peeks overlay writes + draft deltas + scheduled drafts before sentinel commit. */
export function peekRustHotShellMigrationOverlay(
  overlay: HotShellMigrationOverlay,
): HotShellMigrationOverlaySnapshot {
  const rawWrites = [...overlay.writes.entries()];
  const merged = new Map<string, string | null>(rawWrites);
  const draftUpdatesSnapshot = [...overlay.draftUpdates.entries()];
  const draftSnapshot = [...pendingComposerDraftWrites.entries()];
  if (draftUpdatesSnapshot.length > 0 || draftSnapshot.length > 0) {
    const combinedDrafts = new Map<string, string>(draftUpdatesSnapshot);
    for (const [k, v] of draftSnapshot) combinedDrafts.set(k, v);
    merged.set(
      HOT_SHELL_SNAPSHOT_KEY,
      compactHotShellSnapshot(buildUpdatedHotShellDraftSnapshot([...combinedDrafts.entries()])).encoded,
    );
  }
  return {
    clearedAll: overlay.clearedAll,
    entries: [...merged.entries()],
    rawWrites,
    draftUpdatesSnapshot,
    draftSnapshot,
  };
}

export function commitRustHotShellMigrationOverlay(
  overlay: HotShellMigrationOverlay,
  committed: HotShellMigrationOverlaySnapshot,
): void {
  overlay.sentinelCommitted = true;
  if (committed.clearedAll) overlay.clearedAll = false;
  for (const [key, value] of committed.rawWrites) {
    if (overlay.writes.get(key) === value) overlay.writes.delete(key);
  }
  for (const [draftKey, draftText] of committed.draftUpdatesSnapshot) {
    if (overlay.draftUpdates.get(draftKey) === draftText) overlay.draftUpdates.delete(draftKey);
  }
  for (const [draftKey, draftText] of committed.draftSnapshot) {
    if (pendingComposerDraftWrites.get(draftKey) === draftText) {
      pendingComposerDraftWrites.delete(draftKey);
    }
  }
  if (pendingComposerDraftWrites.size === 0) cancelPendingComposerDraftTimer();
}

/** Cancels an active migration overlay unless sentinel committed or bootstrap retry is pending. */
export function cancelRustHotShellMigrationOverlay(
  overlay: HotShellMigrationOverlay,
  options?: { readonly force?: boolean },
): void {
  if (activeMigrationOverlay !== overlay) return;
  if (options?.force === true || (!overlay.sentinelCommitted && !rustHotShellBootstrapPending)) {
    activeMigrationOverlay = null;
  }
}

/**
 * Atomically installs a hydrated Rust-backed KV adapter as the default hot-shell store, applies any
 * late overlay writes and overlapping scheduled composer drafts ON TOP of the hydrated Rust L0 state
 * before firing backend-installed listeners, and closes the legacy `expo-sqlite` handle.
 */
export function completeRustHotShellBackendInstall(
  kv: HotShellKvStore,
  overlay: HotShellMigrationOverlay,
  options?: { readonly syncDurable?: boolean },
): {
  readonly store: HotShellStore;
  readonly lateClearedAll: boolean;
  readonly lateEntries: ReadonlyArray<readonly [string, string | null]>;
  readonly lateDraftUpdates: ReadonlyArray<readonly [string, string]>;
} {
  const lateClearedAll = overlay.clearedAll;
  const lateRawWrites = [...overlay.writes.entries()];
  const lateDraftUpdates = [...overlay.draftUpdates.entries()];
  overlay.clearedAll = false;
  overlay.writes.clear();
  overlay.draftUpdates.clear();
  if (activeMigrationOverlay === overlay) activeMigrationOverlay = null;
  singletonDurable = options?.syncDurable ?? false;
  rustHotShellActive = true;
  rustHotShellBootstrapPending = false;
  singletonStore = createHotShellStore(kv);
  closeLegacyHotShellSqliteHandle({ force: true });
  if (!lateClearedAll) {
    for (const [key, value] of lateRawWrites) {
      if (value === null) kv.deleteKeySync(key);
      else kv.setStringSync(key, value);
    }
    flushScheduledHotShellDraftsToActiveStore(lateDraftUpdates);
    notifyHotShellBackendInstalled();
  }
  return { store: singletonStore, lateClearedAll, lateEntries: lateRawWrites, lateDraftUpdates };
}

/** Installs a Rust-backed KV adapter as the default hot-shell store (`durable` defaults to false). */
export function installRustHotShellKvBackend(
  kv: HotShellKvStore,
  options?: { readonly durable?: boolean },
): HotShellStore {
  singletonDurable = options?.durable ?? false;
  rustHotShellActive = true;
  singletonStore = createHotShellStore(kv);
  closeLegacyHotShellSqliteHandle({ force: true });
  notifyHotShellBackendInstalled();
  return singletonStore;
}
