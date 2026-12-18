import { DatabaseSync } from "node:sqlite";
import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  clearConversationCache,
  conversationCacheScope,
  createConversationCacheThreadPersistence,
  setLaunchConversationCache,
  type ConversationCacheNative,
} from "../connection/conversation-cache";
import {
  createCoalescedCursorKvStore,
  createCoalescedHotShellKvStore,
  flushGoat2CursorPersistenceAsync,
} from "../connection/cursor-persistence";
import { trimActiveRustShellMemory } from "../connection/rust-shell-persistence";
import {
  CATALOG_METADATA_KEY,
  HOT_SHELL_SCHEMA_VERSION,
  HOT_SHELL_SNAPSHOT_KEY,
  createSqliteSyncKvBackend,
  defaultHotShellKvStore,
  isDurableHotShellStorageAvailable,
  isRustHotShellBackendActive,
  readHotShellSnapshotSync,
  readStoredHubEnvironmentIdSync,
  resetHotShellStoreForTests,
  type SyncSqliteDatabaseLike,
} from "./hot-shell-store";
import {
  LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY,
  migrateLegacyHotShellToRust,
} from "./legacyHotShellMigration";
import {
  createActiveRustShellStore,
  getActiveRustShellStore,
  queryCardsInMemoryFallback,
  setActiveRustShellStore,
  summarizeCardsInMemoryFallback,
  type RustShellCardRecord,
  type RustShellKvEntry,
  type RustShellSaveOutcome,
  type RustShellStoreNative,
} from "./rustShellStore";

function openLegacySqliteDb(): {
  readonly db: DatabaseSync;
  readonly adapter: SyncSqliteDatabaseLike;
  readonly closed: () => boolean;
} {
  const db = new DatabaseSync(":memory:");
  let isClosed = false;
  const adapter: SyncSqliteDatabaseLike = {
    execSync: (sql) => {
      db.exec(sql);
    },
    getFirstSync: <T>(sql: string, ...params: ReadonlyArray<string | number>) => {
      const row = db.prepare(sql).get(...params);
      return (row ?? null) as T | null;
    },
    getAllSync: <T>(sql: string, ...params: ReadonlyArray<string | number>) => {
      return db.prepare(sql).all(...params) as ReadonlyArray<T>;
    },
    runSync: (sql, ...params) => db.prepare(sql).run(...params),
    closeSync: () => {
      if (!isClosed) {
        isClosed = true;
        db.close();
      }
    },
  };
  return { db, adapter, closed: () => isClosed };
}

function createFakeUnifiedNative(): {
  readonly native: ConversationCacheNative & RustShellStoreNative;
  readonly kv: Map<string, RustShellKvEntry>;
  readonly cards: Map<string, RustShellCardRecord>;
  readonly scopes: Map<string, { readonly seq: number; readonly payload: string }>;
  readonly stats: { trimCalls: number; clearAllNativeCalls: number };
  setDeferAfterCalls: (calls: number | null, reason?: string) => void;
  setDelayNextSyncDelta: (gate: Promise<void> | null) => void;
} {
  const kv = new Map<string, RustShellKvEntry>();
  const cards = new Map<string, RustShellCardRecord>();
  const scopes = new Map<string, { readonly seq: number; readonly payload: string }>();
  const stats = { trimCalls: 0, clearAllNativeCalls: 0 };
  let deferAfter: { remaining: number; reason: string } | null = null;
  let delayNextSyncDelta: Promise<void> | null = null;

  const outcome = (): RustShellSaveOutcome => {
    if (deferAfter !== null) {
      if (deferAfter.remaining <= 0) {
        return { status: "deferred", reason: deferAfter.reason };
      }
      deferAfter.remaining -= 1;
    }
    return { status: "saved" };
  };

  const native: ConversationCacheNative & RustShellStoreNative = {
    start: async () => ({ phase: "active" }),
    loadBaseline: async (scope) => scopes.get(scope) ?? null,
    saveBaseline: async (scope, seq, payload) => {
      const res = outcome();
      if (res.status === "saved") scopes.set(scope, { seq, payload });
      return res;
    },
    removeScopes: async (keys) => {
      for (const k of keys) scopes.delete(k);
    },
    listScopes: async () => [...scopes.keys()],
    clear: async () => {
      stats.clearAllNativeCalls += 1;
      scopes.clear();
      kv.clear();
      cards.clear();
    },
    getKv: async (key) => kv.get(key) ?? null,
    getKvBatch: async (keys) => keys.flatMap((k) => {
      const entry = kv.get(k);
      return entry !== undefined ? [entry] : [];
    }),
    listKvPrefix: async (prefix, afterKey = null, _nowMs = null, limit = 1024) =>
      [...kv.values()]
        .filter((e) => e.key.startsWith(prefix) && (afterKey == null || e.key > afterKey))
        .sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0))
        .slice(0, limit),
    putKv: async (key, value, version, updatedAtMs, expiresAtMs) => {
      const res = outcome();
      if (res.status === "saved") {
        kv.set(key, { key, value, version, updatedAtMs, expiresAtMs });
      }
      return res;
    },
    deleteKv: async (key) => {
      const res = outcome();
      if (res.status === "saved") kv.delete(key);
      return res;
    },
    pruneExpiredKv: async () => outcome(),
    clearKvPrefix: async (prefix) => {
      const res = outcome();
      if (res.status === "saved") {
        for (const k of [...kv.keys()]) {
          if (k.startsWith(prefix)) kv.delete(k);
        }
      }
      return res;
    },
    clearAllKv: async () => {
      const res = outcome();
      if (res.status === "saved") kv.clear();
      return res;
    },
    upsertShellCards: async (incoming) => {
      const res = outcome();
      if (res.status === "saved") {
        for (const c of incoming) cards.set(`${c.machineId}\0${c.threadId}`, c);
      }
      return res;
    },
    deleteShellCards: async (keys) => {
      const res = outcome();
      if (res.status === "saved") {
        for (const k of keys) cards.delete(`${k.machineId}\0${k.threadId}`);
      }
      return res;
    },
    syncShellDelta: async (upserts, deletes, kvPuts, kvDeletes) => {
      if (delayNextSyncDelta !== null) {
        const gate = delayNextSyncDelta;
        delayNextSyncDelta = null;
        await gate;
      }
      const res = outcome();
      if (res.status === "saved") {
        for (const c of upserts) cards.set(`${c.machineId}\0${c.threadId}`, c);
        for (const k of deletes) cards.delete(`${k.machineId}\0${k.threadId}`);
        for (const e of kvPuts) kv.set(e.key, e);
        for (const k of kvDeletes) kv.delete(k);
      }
      return res;
    },
    clearShellMachine: async (machineId) => {
      const res = outcome();
      if (res.status === "saved") {
        for (const [k, c] of cards) {
          if (c.machineId === machineId) cards.delete(k);
        }
      }
      return res;
    },
    clearAllShellCards: async () => {
      const res = outcome();
      if (res.status === "saved") cards.clear();
      return res;
    },
    queryShellCards: async (filter, cursor, limit) =>
      queryCardsInMemoryFallback([...cards.values()], filter, cursor, limit),
    shellSummary: async () => summarizeCardsInMemoryFallback([...cards.values()]),
    trimMemory: async () => {
      stats.trimCalls += 1;
      return {
        ran: true,
        closedReaders: 2,
        vacuumedPages: 8,
        walBytesBefore: 131_072,
        walBytesAfter: 0,
      };
    },
  };

  return {
    native,
    kv,
    cards,
    scopes,
    stats,
    setDeferAfterCalls: (calls, reason = "paused") => {
      deferAfter = calls === null ? null : { remaining: calls, reason };
    },
    setDelayNextSyncDelta: (gate) => {
      delayNextSyncDelta = gate;
    },
  };
}

describe("legacyHotShellMigration & unified Rust KV steady state", () => {
  afterEach(() => {
    setActiveRustShellStore(null);
    setLaunchConversationCache(null);
    resetHotShellStoreForTests();
  });

  it("migrates legacy goat-hot-shell.db rows once without loss, pins priority keys in L0, closes legacy handle, and skips re-reading on launch #2", async () => {
    const legacy = openLegacySqliteDb();
    const legacyKv = createSqliteSyncKvBackend(legacy.adapter);
    const catalogEnvelope = JSON.stringify({
      schemaVersion: 2,
      metadataDocumentRaw: JSON.stringify({ hub: { environmentId: "env-hub-1" } }),
      credentialIds: [],
      remoteDpopEnvironmentIds: [],
      lastSeenByEnvironmentId: { "env-hub-1": 1_700_000_000_000 },
    });
    const transportLatch = JSON.stringify({
      v: 1,
      configured: "rust",
      pendingActivation: false,
      hintInitPending: true,
      crashes: 1,
      rolledBackAtMs: null,
    });
    const servicesLatch = JSON.stringify({
      v: 1,
      entries: { outbox: { configured: "rust", crashes: 1, rolledBackAtMs: null } },
    });
    const snapshotJson = JSON.stringify({
      schemaVersion: HOT_SHELL_SCHEMA_VERSION,
      savedAt: 1_700_000_010_000,
      lastRoute: "Home",
      activeMachineId: "env-hub-1",
      machines: [],
      cards: [],
      pinnedBots: [],
      inboxCounts: { needsYou: 2, unread: 4, pendingApprovals: 1 },
      cursors: { "env-hub-1": "seq:77" },
      composerDrafts: { "env-hub-1:thr-1": "Keep this draft!" },
      outboxCount: 0,
    });

    legacyKv.setStringSync(CATALOG_METADATA_KEY, catalogEnvelope);
    legacyKv.setStringSync("goat.mobile.pen_transport.v1", transportLatch);
    legacyKv.setStringSync("goat.mobile.pen_services.v1", servicesLatch);
    legacyKv.setStringSync(HOT_SHELL_SNAPSHOT_KEY, snapshotJson);
    legacyKv.setStringSync("resume-retired:\"env-retired\"", "1");
    legacyKv.setStringSync("goat2:shell-cursor:env-hub-1", JSON.stringify({ epoch: "e1", cardSeq: 9 }));
    // Insert retired key directly via SQL to verify importer drops it.
    legacy.adapter.runSync(
      "INSERT INTO hot_shell_kv (key, value, updated_at) VALUES (?, ?, ?)",
      "goat.mobile.part12.v1",
      "{}",
      1_700_000_000_000,
    );
    // Add 300 extra bulk keys (> 256 L0 cache capacity) to verify priority keys are never evicted.
    for (let i = 0; i < 300; i += 1) {
      legacyKv.setStringSync(`z-bulk:${String(i).padStart(4, "0")}`, `val-${i}`);
    }

    const fake = createFakeUnifiedNative();
    const store = createActiveRustShellStore(fake.native, { nowMs: () => 1_700_000_050_000 });
    setActiveRustShellStore(store);

    const first = await migrateLegacyHotShellToRust({
      native: store.native,
      kvAdapter: store.kvAdapter,
      nowMs: () => 1_700_000_050_000,
      openLegacyDb: () => legacy.adapter,
    });

    expect(first).toEqual({ status: "migrated", imported: 306, skipped: 1 });
    expect(legacy.closed()).toBe(true);
    expect(isDurableHotShellStorageAvailable()).toBe(true);
    expect(isRustHotShellBackendActive()).toBe(true);
    expect(fake.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)).toBe(true);
    expect(fake.kv.has("goat.mobile.part12.v1")).toBe(false);

    // Priority keys are immediately available synchronously in L0 despite > 256 total rows.
    expect(readStoredHubEnvironmentIdSync()).toBe("env-hub-1");
    expect(defaultHotShellKvStore.getStringSync("goat.mobile.pen_transport.v1")).toBe(transportLatch);
    expect(defaultHotShellKvStore.getStringSync("goat.mobile.pen_services.v1")).toBe(servicesLatch);
    expect(defaultHotShellKvStore.getStringSync("resume-retired:\"env-retired\"")).toBe("1");
    expect(readHotShellSnapshotSync()?.composerDrafts["env-hub-1:thr-1"]).toBe("Keep this draft!");

    // Evicted non-priority keys still read through cleanly via getStringAsync from Rust SQLite.
    expect(await defaultHotShellKvStore.getStringAsync?.("z-bulk:0000")).toBe("val-0");

    // Launch #2: sentinel already exists -> legacy DB is NEVER even opened!
    let legacyOpenedOnSecondLaunch = false;
    resetHotShellStoreForTests();
    const store2 = createActiveRustShellStore(fake.native, { nowMs: () => 1_700_000_060_000 });
    setActiveRustShellStore(store2);
    const second = await migrateLegacyHotShellToRust({
      native: store2.native,
      kvAdapter: store2.kvAdapter,
      nowMs: () => 1_700_000_060_000,
      openLegacyDb: () => {
        legacyOpenedOnSecondLaunch = true;
        return null;
      },
    });
    expect(second).toEqual({ status: "already-migrated", imported: 0, skipped: 0 });
    expect(legacyOpenedOnSecondLaunch).toBe(false);
    expect(readStoredHubEnvironmentIdSync()).toBe("env-hub-1");
  });

  it("handles mid-migration deferral without losing data, preserves existing Rust rows, and replays concurrent writes on swap", async () => {
    const legacy = openLegacySqliteDb();
    const legacyKv = createSqliteSyncKvBackend(legacy.adapter);
    legacyKv.setStringSync("goat.mobile.pen_transport.v1", "{\"crashes\":0}");
    legacyKv.setStringSync("k:already-in-rust", "old-legacy");
    legacyKv.setStringSync("k:legacy-only", "migrated-ok");

    const fake = createFakeUnifiedNative();
    // Pre-populate a newer key in Rust that must NOT be clobbered by legacy import.
    fake.kv.set("k:already-in-rust", {
      key: "k:already-in-rust",
      value: "newer-rust",
      version: 5,
      updatedAtMs: 1_700_000_100_000,
      expiresAtMs: null,
    });
    const store = createActiveRustShellStore(fake.native, { nowMs: () => 1_700_000_100_000 });
    setActiveRustShellStore(store);

    // Defer the very first write -> sentinel must NOT be written and backend must NOT switch.
    fake.setDeferAfterCalls(0, "paused");
    const deferred = await migrateLegacyHotShellToRust({
      native: store.native,
      kvAdapter: store.kvAdapter,
      openLegacyDb: () => legacy.adapter,
    });
    expect(deferred.status).toBe("deferred");
    expect(fake.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)).toBe(false);
    expect(isRustHotShellBackendActive()).toBe(false);

    // Retry with a concurrent JS write landing while syncShellDelta is in flight!
    const legacy2 = openLegacySqliteDb();
    const legacyKv2 = createSqliteSyncKvBackend(legacy2.adapter);
    legacyKv2.setStringSync("goat.mobile.pen_transport.v1", "{\"crashes\":0}");
    legacyKv2.setStringSync("k:already-in-rust", "old-legacy");
    legacyKv2.setStringSync("k:legacy-only", "migrated-ok");

    fake.setDeferAfterCalls(null);
    let releaseDelta!: () => void;
    fake.setDelayNextSyncDelta(new Promise<void>((resolve) => { releaseDelta = resolve; }));

    const retryPromise = migrateLegacyHotShellToRust({
      native: store.native,
      kvAdapter: store.kvAdapter,
      openLegacyDb: () => legacy2.adapter,
    });

    // Simulate synchronous crash-latch update arriving while migration awaits Rust I/O.
    await Promise.resolve();
    defaultHotShellKvStore.setStringSync("goat.mobile.pen_transport.v1", "{\"crashes\":2,\"hintInitPending\":true}");
    releaseDelta();

    const completed = await retryPromise;
    expect(completed.status).toBe("migrated");
    await store.kvAdapter.drainInFlight();

    // Existing Rust row preserved, legacy-only row imported, and concurrent write won!
    expect(fake.kv.get("k:already-in-rust")?.value).toBe("newer-rust");
    expect(fake.kv.get("k:legacy-only")?.value).toBe("migrated-ok");
    expect(defaultHotShellKvStore.getStringSync("goat.mobile.pen_transport.v1")).toBe(
      "{\"crashes\":2,\"hintInitPending\":true}",
    );
    expect(fake.kv.get("goat.mobile.pen_transport.v1")?.value).toBe(
      "{\"crashes\":2,\"hintInitPending\":true}",
    );
  });

  it("preserves durable catalog metadata, crash-latches, and migration sentinel during Clear All Caches and supports cursor flush + trimMemory", async () => {
    const fake = createFakeUnifiedNative();
    const store = createActiveRustShellStore(fake.native, { nowMs: () => 1_700_000_200_000 });
    setActiveRustShellStore(store);
    await migrateLegacyHotShellToRust({
      native: store.native,
      kvAdapter: store.kvAdapter,
      openLegacyDb: () => null,
    });

    // Write durable user metadata + latches + disposable caches.
    await defaultHotShellKvStore.setStringAsync?.(CATALOG_METADATA_KEY, "{\"schemaVersion\":2,\"hub\":true}");
    await defaultHotShellKvStore.setStringAsync?.("goat.mobile.pen_transport.v1", "{\"crashes\":1}");
    await defaultHotShellKvStore.setStringAsync?.("resume-retired:\"env-a\"", "1");
    await defaultHotShellKvStore.setStringAsync?.(HOT_SHELL_SNAPSHOT_KEY, "{\"schemaVersion\":1}");
    await defaultHotShellKvStore.setStringAsync?.("goat2:shell-cursor:env-a", "{\"seq\":5}");
    await defaultHotShellKvStore.setStringAsync?.("goat2:thread-cursor:env-a:t1", "{\"seq\":9}");
    fake.scopes.set(conversationCacheScope("env-a", "t1"), { seq: 9, payload: "cached-thread" });
    await store.native.upsertShellCards(
      [
        {
          machineId: JSON.stringify(["env-a", "env-a"]),
          threadId: "t1",
          projectId: "p1",
          parentThreadId: null,
          title: "Cached card",
          status: "idle",
          running: false,
          needsYou: false,
          archived: false,
          updatedAtMs: 1_700_000_200_000,
          cardSeq: 1,
        },
      ],
      true,
    );

    const cache = createConversationCacheThreadPersistence({
      native: fake.native,
      codec: {
        encode: (b: { readonly cursor: { readonly seq: number } }) => ({ text: JSON.stringify(b), bytes: 32 }),
        decode: (t) => JSON.parse(t) as { readonly cursor: { readonly seq: number } },
      },
      kv: defaultHotShellKvStore,
      appState: () => "active",
      isBot: () => false,
      unknownBytes: 1024,
    });
    setLaunchConversationCache(cache);

    await clearConversationCache({ type: "all" }, async () => fake.native);

    // Disposable caches are wiped.
    expect(fake.scopes.size).toBe(0);
    expect(fake.cards.size).toBe(0);
    expect(fake.kv.has(HOT_SHELL_SNAPSHOT_KEY)).toBe(false);
    expect(fake.kv.has("goat2:shell-cursor:env-a")).toBe(false);
    expect(fake.kv.has("goat2:thread-cursor:env-a:t1")).toBe(false);
    expect(fake.stats.clearAllNativeCalls).toBe(0);

    // Durable metadata, crash-latches, retirement markers, and migration sentinel survive!
    expect(fake.kv.get(CATALOG_METADATA_KEY)?.value).toBe("{\"schemaVersion\":2,\"hub\":true}");
    expect(fake.kv.get("goat.mobile.pen_transport.v1")?.value).toBe("{\"crashes\":1}");
    expect(fake.kv.get("resume-retired:\"env-a\"")?.value).toBe("1");
    expect(fake.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)).toBe(true);

    // Steady-state cursor persistence flushes through Rust KV adapter + trimMemory evicts L0 safely.
    const coalesced = createCoalescedCursorKvStore(defaultHotShellKvStore, { debounceMs: 500 });
    const coalescedKv = createCoalescedHotShellKvStore(coalesced, defaultHotShellKvStore);
    await coalescedKv.setStringAsync?.("goat2:shell-cursor:env-b", "{\"seq\":42}");
    await flushGoat2CursorPersistenceAsync();
    expect(fake.kv.get("goat2:shell-cursor:env-b")?.value).toBe("{\"seq\":42}");

    const trimReport = await trimActiveRustShellMemory();
    expect(trimReport?.ran).toBe(true);
    expect(trimReport?.walBytesAfter).toBe(0);
    // L0 cache was evicted by trimMemory, yet async read-through still retrieves durable catalog metadata!
    expect(defaultHotShellKvStore.getStringSync(CATALOG_METADATA_KEY)).toBeNull();
    expect(await defaultHotShellKvStore.getStringAsync?.(CATALOG_METADATA_KEY)).toBe(
      "{\"schemaVersion\":2,\"hub\":true}",
    );
    expect(getActiveRustShellStore()).toBe(store);
  });
});
