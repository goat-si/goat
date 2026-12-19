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
  defaultCoalescedCursorKvStore,
  defaultCoalescedCursorStore,
  flushGoat2CursorPersistenceAsync,
} from "../connection/cursor-persistence";
import {
  resumeCacheBlocked,
  retireResumeCache,
} from "../connection/resumeCacheRetirement";
import {
  PEN_TRANSPORT_STORAGE_KEY,
  penTransportLaunch,
  resetPenTransportSwitchForTests,
} from "../connection/penTransportSwitch";
import {
  clearActiveRustShellEnvironment,
  createLazyLaunchRustShellPersistence,
  selectRustShellPersistence,
  trimActiveRustShellMemory,
  type PersistedRustShellBaseline,
} from "../connection/rust-shell-persistence";
import {
  createShellColdIndexMemo,
  writeShellColdIndex,
} from "./shell-cold-index";
import { createRustShellKvAdapter } from "./rustShellKvAdapter";
import {
  CATALOG_METADATA_KEY,
  HOT_SHELL_SCHEMA_VERSION,
  HOT_SHELL_SNAPSHOT_KEY,
  LEGACY_DB_MIGRATED_MARKER_KEY,
  createSqliteSyncKvBackend,
  defaultHotShellKvStore,
  flushHotShellComposerDraftWrites,
  isDurableHotShellStorageAvailable,
  isRustHotShellBackendActive,
  readHotShellSnapshotSync,
  readStoredHubEnvironmentIdSync,
  registerHotShellBackendInstalledHook,
  resetHotShellStoreForTests,
  scheduleHotShellComposerDraftWrite,
  updateHotShellComposerDraftSync,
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
  type RustShellNativeStatus,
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
      return (row ?? null) as unknown as T | null;
    },
    getAllSync: <T>(sql: string, ...params: ReadonlyArray<string | number>) => {
      return db.prepare(sql).all(...params) as unknown as ReadonlyArray<T>;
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
  readonly stats: { trimCalls: number; clearAllNativeCalls: number; listKvPrefixCalls: number };
  setStatus: (status: RustShellNativeStatus) => void;
  setDeferAfterCalls: (calls: number | null, reason?: string) => void;
  setDelayNextSyncDelta: (gate: Promise<void> | null) => void;
} {
  const kv = new Map<string, RustShellKvEntry>();
  const cards = new Map<string, RustShellCardRecord>();
  const scopes = new Map<string, { readonly seq: number; readonly payload: string }>();
  const stats = { trimCalls: 0, clearAllNativeCalls: 0, listKvPrefixCalls: 0 };
  let nativeStatus: RustShellNativeStatus = { phase: "active", generation: 1 };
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
    start: async () => nativeStatus,
    status: async () => nativeStatus,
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
    getKvBatch: async (keys) =>
      keys.flatMap((k) => {
        const entry = kv.get(k);
        return entry !== undefined ? [entry] : [];
      }),
    listKvPrefix: async (prefix, afterKey = null, _nowMs = null, limit = 1024) => {
      stats.listKvPrefixCalls += 1;
      return [...kv.values()]
        .filter((e) => e.key.startsWith(prefix) && (afterKey == null || e.key > afterKey))
        .sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0))
        .slice(0, limit);
    },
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
    setStatus: (s) => {
      nativeStatus = s;
    },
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

  it("migrates legacy goat-hot-shell.db rows + shell baselines once without loss, pins durable guards across 300 writes + trimMemory, and skips full-table hydration on launch #2", async () => {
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
    const legacyBaseline = JSON.stringify({
      cursor: { epoch: "ep-1", cardSeq: 9 },
      cards: [
        {
          id: "thr-migrated-1",
          projectId: "proj-1",
          title: "Migrated thread",
          status: "idle",
          updatedAt: "2026-12-18T10:00:00.000Z",
          cardSeq: 9,
          engine: { id: "codex", kind: "codex" },
        },
      ],
    });

    legacyKv.setStringSync(CATALOG_METADATA_KEY, catalogEnvelope);
    legacyKv.setStringSync("goat.mobile.pen_transport.v1", transportLatch);
    legacyKv.setStringSync(HOT_SHELL_SNAPSHOT_KEY, snapshotJson);
    legacyKv.setStringSync("resume-retired:\"env-retired\"", "1");
    legacyKv.setStringSync("goat2:shell-cursor:env-hub-1", JSON.stringify({ epoch: "ep-1", cardSeq: 9 }));
    legacyKv.setStringSync("goat2:shell-baseline:env-hub-1", legacyBaseline);
    legacy.adapter.runSync(
      "INSERT INTO hot_shell_kv (key, value, updated_at) VALUES (?, ?, ?)",
      "goat.mobile.part12.v1",
      "{}",
      1_700_000_000_000,
    );
    for (let i = 0; i < 300; i += 1) {
      legacyKv.setStringSync(`z-bulk:${String(i).padStart(4, "0")}`, `val-${i}`);
    }

    const fake = createFakeUnifiedNative();
    const persistence = await selectRustShellPersistence({
      resolveNative: async () => fake.native,
      fallback: { loadCursor: () => null, saveCursor: () => undefined },
      kv: defaultHotShellKvStore,
      validateCursor: (raw) =>
        typeof raw === "object" && raw !== null && "epoch" in raw && "cardSeq" in raw
          ? (raw as { epoch: string; cardSeq: number })
          : null,
      appState: () => "active",
      openLegacyDb: () => legacy.adapter,
    });

    expect(legacy.closed()).toBe(true);
    expect(isRustHotShellBackendActive()).toBe(true);
    // Sync durability flag stays honest (false for write-behind async Rust KV).
    expect(isDurableHotShellStorageAvailable()).toBe(false);
    expect(fake.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)).toBe(true);
    expect(fake.kv.has("goat.mobile.part12.v1")).toBe(false);

    // P1 #10: Migrated shell cursor & baseline are immediately reachable through selected Rust persistence!
    const loadedCursor = await persistence.loadCursor("env-hub-1");
    expect(loadedCursor).toEqual({ epoch: "ep-1", cardSeq: 9 });
    const loadedBaseline = await persistence.loadBaseline?.("env-hub-1");
    expect(loadedBaseline?.cards).toHaveLength(1);

    // P0 #7: Authoritative retirement markers survive > 260 bulk writes AND evictMemoryCache / trimMemory!
    for (let i = 0; i < 270; i += 1) {
      defaultHotShellKvStore.setStringSync(`churn:${i}`, `v-${i}`);
    }
    expect(resumeCacheBlocked("env-retired")).toBe(true);
    await trimActiveRustShellMemory();
    expect(resumeCacheBlocked("env-retired")).toBe(true);
    expect(readStoredHubEnvironmentIdSync()).toBe("env-hub-1");
    expect(defaultHotShellKvStore.getStringSync("goat.mobile.pen_transport.v1")).toBe(transportLatch);

    // Evicted non-durable bulk keys still read through cleanly via getStringAsync.
    expect(await defaultHotShellKvStore.getStringAsync?.("z-bulk:0000")).toBe("val-0");

    // Launch #2: already migrated -> legacy DB is NEVER opened AND full-table hydratePrefix("") is NOT called!
    let legacyOpenedOnLaunch2 = false;
    const prefixCallsBefore = fake.stats.listKvPrefixCalls;
    resetHotShellStoreForTests();
    const store2 = createActiveRustShellStore(fake.native, { nowMs: () => 1_700_000_060_000 });
    setActiveRustShellStore(store2);
    const second = await migrateLegacyHotShellToRust({
      native: store2.native,
      kvAdapter: store2.kvAdapter,
      openLegacyDb: () => {
        legacyOpenedOnLaunch2 = true;
        return null;
      },
    });
    expect(second).toEqual({ status: "already-migrated", imported: 0, skipped: 0 });
    expect(legacyOpenedOnLaunch2).toBe(false);
    // Only targeted `resume-retired:` prefix was queried (1 call), never full-table scan.
    expect(fake.stats.listKvPrefixCalls - prefixCallsBefore).toBe(1);
    expect(readStoredHubEnvironmentIdSync()).toBe("env-hub-1");
    expect(resumeCacheBlocked("env-retired")).toBe(true);
  });

  it("propagates SQLITE_BUSY errors, blocks oversized durable rows, reconciles stale rows & tombstones on retry, and captures snapshot/draft writes atomically with sentinel", async () => {
    // 1. P0 #2: Schema SQLITE_BUSY error must propagate and NEVER commit sentinel!
    const busyFake = createFakeUnifiedNative();
    const busyStore = createActiveRustShellStore(busyFake.native);
    const busyDb: SyncSqliteDatabaseLike = {
      execSync: () => undefined,
      getFirstSync: () => {
        throw new Error("SQLITE_BUSY: database is locked");
      },
      runSync: () => undefined,
    };
    await expect(
      migrateLegacyHotShellToRust({
        native: busyStore.native,
        kvAdapter: busyStore.kvAdapter,
        openLegacyDb: () => busyDb,
      }),
    ).rejects.toThrow("SQLITE_BUSY");
    expect(busyFake.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)).toBe(false);
    expect(isRustHotShellBackendActive()).toBe(false);

    // 2. P1 #9: Oversized (> 1 MiB) durable catalog value blocks migration instead of silently dropping!
    const oversizedLegacy = openLegacySqliteDb();
    createSqliteSyncKvBackend(oversizedLegacy.adapter).setStringSync(
      CATALOG_METADATA_KEY,
      "x".repeat(1_048_577),
    );
    const blocked = await migrateLegacyHotShellToRust({
      native: busyStore.native,
      kvAdapter: busyStore.kvAdapter,
      openLegacyDb: () => oversizedLegacy.adapter,
    });
    expect(blocked.status).toBe("blocked");
    expect(busyFake.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)).toBe(false);

    // 3. P1 #8: Deferred/inactive native status aborts cleanly without empty install!
    busyFake.setStatus({ phase: "quiescent", generation: 1 });
    const inactive = await migrateLegacyHotShellToRust({
      native: busyStore.native,
      kvAdapter: busyStore.kvAdapter,
      openLegacyDb: () => null,
    });
    expect(inactive.status).toBe("deferred");
    expect(isRustHotShellBackendActive()).toBe(false);

    // 4. P0 #3 + #4 + #5: Interrupted retry updates stale staged rows, deletes tombstoned keys,
    //    preserves newer version>=2 Rust rows, and captures updateHotShellComposerDraftSync atomically!
    const legacy = openLegacySqliteDb();
    const legacyKv = createSqliteSyncKvBackend(legacy.adapter);
    legacyKv.setStringSync(CATALOG_METADATA_KEY, "{\"schemaVersion\":2,\"v\":\"old\"}");
    legacyKv.setStringSync("k:will-delete", "gone-soon");
    legacyKv.setStringSync("k:steady-rust", "old-legacy");

    const fake = createFakeUnifiedNative();
    fake.kv.set("k:steady-rust", {
      key: "k:steady-rust",
      value: "newer-rust-v2",
      version: 2,
      updatedAtMs: 1_700_000_100_000,
      expiresAtMs: null,
    });
    const store = createActiveRustShellStore(fake.native, { nowMs: () => 1_700_000_100_000 });
    setActiveRustShellStore(store);

    // Allow staging chunk to commit, then defer sentinel commit!
    fake.setDeferAfterCalls(1, "paused");
    const firstPass = await migrateLegacyHotShellToRust({
      native: store.native,
      kvAdapter: store.kvAdapter,
      openLegacyDb: () => legacy.adapter,
    });
    expect(firstPass.status).toBe("deferred");
    expect(fake.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)).toBe(false);
    expect(fake.kv.get(CATALOG_METADATA_KEY)?.value).toBe("{\"schemaVersion\":2,\"v\":\"old\"}");

    // While still on legacy DB, update catalog to "new" and delete "k:will-delete".
    const legacy2 = openLegacySqliteDb();
    const legacyKv2 = createSqliteSyncKvBackend(legacy2.adapter);
    legacyKv2.setStringSync(CATALOG_METADATA_KEY, "{\"schemaVersion\":2,\"v\":\"new\"}");
    legacyKv2.setStringSync("k:steady-rust", "old-legacy");

    fake.setDeferAfterCalls(null);
    let releaseDelta!: () => void;
    fake.setDelayNextSyncDelta(new Promise<void>((resolve) => { releaseDelta = resolve; }));

    const retryPromise = migrateLegacyHotShellToRust({
      native: store.native,
      kvAdapter: store.kvAdapter,
      openLegacyDb: () => legacy2.adapter,
    });

    // P0 #5: Snapshot/composer draft writes during migration MUST be captured in the overlay!
    await Promise.resolve();
    updateHotShellComposerDraftSync("env-1:thr-draft", "typed during migration");
    scheduleHotShellComposerDraftWrite("env-1:thr-sched", "scheduled draft");
    releaseDelta();

    const completed = await retryPromise;
    expect(completed.status).toBe("migrated");
    expect(fake.kv.get(CATALOG_METADATA_KEY)?.value).toBe("{\"schemaVersion\":2,\"v\":\"new\"}");
    expect(fake.kv.has("k:will-delete")).toBe(false);
    expect(fake.kv.get("k:steady-rust")?.value).toBe("newer-rust-v2");
    expect(readHotShellSnapshotSync()?.composerDrafts["env-1:thr-draft"]).toBe(
      "typed during migration",
    );
    expect(readHotShellSnapshotSync()?.composerDrafts["env-1:thr-sched"]).toBe("scheduled draft");
  });

  it("preserves durable metadata/latches across BOTH direct clearAllAsync() and Clear All Caches, and prevents dirty cursor resurrection + stale snapshot reads", async () => {
    const fake = createFakeUnifiedNative();
    const store = createActiveRustShellStore(fake.native, { nowMs: () => 1_700_000_200_000 });
    setActiveRustShellStore(store);
    await migrateLegacyHotShellToRust({
      native: store.native,
      kvAdapter: store.kvAdapter,
      openLegacyDb: () => null,
    });

    await defaultHotShellKvStore.setStringAsync?.(CATALOG_METADATA_KEY, "{\"schemaVersion\":2,\"hub\":true}");
    await defaultHotShellKvStore.setStringAsync?.("goat.mobile.pen_transport.v1", "{\"crashes\":1}");
    await defaultHotShellKvStore.setStringAsync?.("goat.mobile.pen_services.v1", "{\"v\":1}");
    await defaultHotShellKvStore.setStringAsync?.("resume-retired:\"env-a\"", "1");
    await defaultHotShellKvStore.setStringAsync?.("ephemeral:key", "drop-me");

    // P0 #1: Direct `clearAllAsync()` NEVER deletes durable metadata, latches, retirement markers, or sentinel!
    const clearDirect = await store.kvAdapter.clearAllAsync();
    expect(clearDirect.status).toBe("saved");
    expect(fake.kv.has("ephemeral:key")).toBe(false);
    expect(fake.kv.get(CATALOG_METADATA_KEY)?.value).toBe("{\"schemaVersion\":2,\"hub\":true}");
    expect(fake.kv.get("goat.mobile.pen_transport.v1")?.value).toBe("{\"crashes\":1}");
    expect(fake.kv.get("goat.mobile.pen_services.v1")?.value).toBe("{\"v\":1}");
    expect(fake.kv.get("resume-retired:\"env-a\"")?.value).toBe("1");
    expect(fake.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)).toBe(true);

    // P1 #11: Queue a coalesced dirty cursor + populate decoded snapshot + seed cards, then Clear All Caches!
    updateHotShellComposerDraftSync("env-a:t1", "ephemeral-draft");
    expect(readHotShellSnapshotSync()).not.toBeNull();
    defaultCoalescedCursorKvStore.setStringSync("goat2:shell-cursor:env-a", "{\"seq\":55}");
    expect(defaultCoalescedCursorStore.pendingCount()).toBe(1);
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

    const revBefore = store.getRevision();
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
    await flushGoat2CursorPersistenceAsync();

    // Dirty cursor did NOT resurrect, decoded snapshot is invalidated, revision bumped!
    expect(defaultCoalescedCursorStore.pendingCount()).toBe(0);
    expect(fake.kv.has("goat2:shell-cursor:env-a")).toBe(false);
    expect(readHotShellSnapshotSync()).toBeNull();
    expect(store.getRevision()).toBeGreaterThan(revBefore);
    expect(fake.scopes.size).toBe(0);
    expect(fake.cards.size).toBe(0);
    expect(fake.stats.clearAllNativeCalls).toBe(0);

    // Durable metadata & retirement markers still intact!
    expect(fake.kv.get(CATALOG_METADATA_KEY)?.value).toBe("{\"schemaVersion\":2,\"hub\":true}");
    expect(resumeCacheBlocked("env-a")).toBe(true);
    expect(getActiveRustShellStore()).toBe(store);

    // Verify `retireResumeCache` remains intact on active Rust KV.
    let cleared = false;
    await retireResumeCache("env-b", async () => {
      cleared = true;
    });
    expect(cleared).toBe(true);
  });

  it("partial subscription saveBaseline(env, null) clears resumable manifest while keeping live shell_cards queryable", async () => {
    const fake = createFakeUnifiedNative();
    const persistence = await selectRustShellPersistence({
      resolveNative: async () => fake.native,
      fallback: { loadCursor: () => null, saveCursor: () => undefined },
      kv: defaultHotShellKvStore,
      appState: () => "active",
      validateCursor: (raw) =>
        typeof raw === "object" && raw !== null && "epoch" in raw && "cardSeq" in raw
          ? (raw as { epoch: string; cardSeq: number })
          : null,
    });
    const baseline: PersistedRustShellBaseline = {
      cursor: { epoch: "ep-partial", cardSeq: 5 },
      cards: [
        {
          id: "t-partial",
          projectId: "proj-1",
          title: "Partial subscription live card",
          updatedAt: "2026-12-18T12:00:00.000Z",
          archivedAt: null,
        },
      ] as unknown as PersistedRustShellBaseline["cards"],
    };
    await persistence.saveBaseline?.("env-partial", baseline);
    expect(await persistence.loadCursor("env-partial")).toEqual({
      epoch: "ep-partial",
      cardSeq: 5,
    });
    expect(fake.cards.size).toBe(1);

    // Re-run `re-syncs` test count adjustment in `legacyHotShellMigration.test.ts` — verify all Round 2 P1/P2 fixes:
    // Partial project subscription invalidates resumable baseline (`null`), NOT live indexed cards!
    await persistence.saveBaseline?.("env-partial", null);
    expect(await persistence.loadCursor("env-partial")).toBeNull();
    expect(await persistence.loadBaseline?.("env-partial")).toBeNull();
    expect(fake.cards.size).toBe(1);
  });

  it("preserves v2 catalog on staging retry, migrates real 110-card compact cold index, keeps drafts across deferred sentinel, honors migrated Pen latch, prevents deferred cursor resurrection, fences in-flight getStringAsync, and defaults standalone adapter to preserveDurableKeys=true", async () => {
    resetPenTransportSwitchForTests();

    // 1. Real 110-card compact cold index written by production `writeShellColdIndex` (`goat2:shell-index:<env>`)
    //    + migrated Pen crash latch (`crashes: 2, rolledBackAtMs: 10`) + v2 steady-state catalog protection.
    const legacy = openLegacySqliteDb();
    const legacyKv = createSqliteSyncKvBackend(legacy.adapter);
    const memo = createShellColdIndexMemo();
    const cards110 = Array.from({ length: 110 }, (_, idx) => ({
      id: `thr-compact-${String(idx).padStart(3, "0")}`,
      projectId: "proj-compact",
      title: `Compact card #${idx}`,
      updatedAt: new Date(1_700_000_000_000 + idx * 1_000).toISOString(),
      archivedAt: null,
      cardSeq: idx + 1,
      engine: { kind: "codex" },
    }));
    const written = writeShellColdIndex(
      legacyKv,
      "env-compact",
      { cursor: { epoch: "ep-compact", cardSeq: 110 }, cards: cards110, inbox: [] },
      memo,
    );
    expect(written.status).toBe("written");
    legacyKv.setStringSync(
      PEN_TRANSPORT_STORAGE_KEY,
      JSON.stringify({
        v: 1,
        configured: "go",
        pendingActivation: false,
        crashes: 2,
        rolledBackAtMs: 10,
      }),
    );

    const fake = createFakeUnifiedNative();
    // Pre-seed staging manifest naming `CATALOG_METADATA_KEY` (absent from legacy DB) while Rust
    // already holds a steady-state version=2 catalog row: retry must NEVER delete the v2 catalog!
    fake.kv.set("goat2:legacy-hot-shell-staging:v1", {
      key: "goat2:legacy-hot-shell-staging:v1",
      value: JSON.stringify([CATALOG_METADATA_KEY]),
      version: 1,
      updatedAtMs: 1_700_000_000_000,
      expiresAtMs: null,
    });
    fake.kv.set(CATALOG_METADATA_KEY, {
      key: CATALOG_METADATA_KEY,
      value: JSON.stringify({ schemaVersion: 2, hub: "v2-preserved" }),
      version: 2,
      updatedAtMs: 1_700_000_100_000,
      expiresAtMs: null,
    });

    // Schedule a composer draft, defer the sentinel tx once, then retry: draft must survive!
    scheduleHotShellComposerDraftWrite("env-compact:thr-compact-000", "Do not lose on deferral");
    fake.setDeferAfterCalls(1, "paused-on-sentinel");
    const store = createActiveRustShellStore(fake.native);
    setActiveRustShellStore(store);

    const deferredAttempt = await migrateLegacyHotShellToRust({
      native: fake.native,
      kvAdapter: store.kvAdapter,
      cardSync: store.cardSync,
      openLegacyDb: () => legacy.adapter,
    });
    expect(deferredAttempt.status).toBe("deferred");

    // Re-open fresh handle for retry (custom handle was closed in finally of deferred attempt).
    const legacyRetry = openLegacySqliteDb();
    const retryKv = createSqliteSyncKvBackend(legacyRetry.adapter);
    writeShellColdIndex(
      retryKv,
      "env-compact",
      { cursor: { epoch: "ep-compact", cardSeq: 110 }, cards: cards110, inbox: [] },
      createShellColdIndexMemo(),
    );
    retryKv.setStringSync(
      PEN_TRANSPORT_STORAGE_KEY,
      JSON.stringify({
        v: 1,
        configured: "go",
        pendingActivation: false,
        crashes: 2,
        rolledBackAtMs: 10,
      }),
    );
    fake.setDeferAfterCalls(null);
    const migrated = await migrateLegacyHotShellToRust({
      native: fake.native,
      kvAdapter: store.kvAdapter,
      cardSync: store.cardSync,
      openLegacyDb: () => legacyRetry.adapter,
    });
    expect(migrated.status).toBe("migrated");

    // P1 #1: Version-2 catalog survived staging cleanup!
    expect(fake.kv.get(CATALOG_METADATA_KEY)?.value).toBe(
      JSON.stringify({ schemaVersion: 2, hub: "v2-preserved" }),
    );
    // P1 #2: ALL 110 real compact-index cards migrated into Rust `shell_cards` + manifest created!
    expect(fake.cards.size).toBe(110);
    expect(fake.kv.has("goat2:shell-rust-baseline:env-compact")).toBe(true);
    // P1 #3: Scheduled composer draft survived the earlier sentinel deferral!
    expect(readHotShellSnapshotSync()?.composerDrafts["env-compact:thr-compact-000"]).toBe(
      "Do not lose on deferral",
    );
    // P1 #4: Honest sync durability (`false`), yet migrated Pen crash latch is HONORED!
    expect(isDurableHotShellStorageAvailable()).toBe(false);
    expect(penTransportLaunch()).toEqual({
      backend: "rust",
      hintFile: false,
      hintFileReason: "latched",
      latchedAtMs: 10,
    });

    // P1 #6: Deferred baseline save followed by `saveBaseline(env, null)` must NEVER resurrect cursor on `flushPending()`.
    const persistence = await selectRustShellPersistence({
      resolveNative: async () => fake.native,
      fallback: { loadCursor: () => null, saveCursor: () => undefined },
      kv: defaultHotShellKvStore,
      appState: () => "active",
      validateCursor: (raw) =>
        typeof raw === "object" && raw !== null && "epoch" in raw && "cardSeq" in raw
          ? (raw as { epoch: string; cardSeq: number })
          : null,
    });
    const activeAfterSelect = getActiveRustShellStore()!;
    fake.setDeferAfterCalls(0, "paused-before-save");
    await persistence.saveBaseline?.("env-resurrect", {
      cursor: { epoch: "e", cardSeq: 4 },
      cards: cards110.slice(0, 1) as unknown as PersistedRustShellBaseline["cards"],
    });
    fake.setDeferAfterCalls(null);
    await persistence.saveCursor("env-resurrect", null);
    await persistence.saveBaseline?.("env-resurrect", null);
    expect(await persistence.loadCursor("env-resurrect")).toBeNull();
    await activeAfterSelect.cardSync.flushPending();
    expect(await persistence.loadCursor("env-resurrect")).toBeNull();

    // P2 #2: Delayed uncached `getStringAsync` completing after `invalidateCacheKeys` must not repopulate L0.
    fake.kv.set("goat2:shell-cursor:delayed", {
      key: "goat2:shell-cursor:delayed",
      value: "{\"seq\":9}",
      version: 2,
      updatedAtMs: 1_700_000_000_000,
      expiresAtMs: null,
    });
    let releaseRead!: () => void;
    const delayedNative: RustShellStoreNative = {
      ...fake.native,
      getKv: async (key, now) => {
        if (key === "goat2:shell-cursor:delayed") {
          await new Promise<void>((r) => {
            releaseRead = r;
          });
        }
        return fake.native.getKv(key, now);
      },
    };
    const standalone = createRustShellKvAdapter(delayedNative);
    const inFlightRead = standalone.getStringAsync("goat2:shell-cursor:delayed");
    standalone.invalidateCacheKeys(["goat2:shell-"], []);
    releaseRead();
    expect(await inFlightRead).toBeNull();
    expect(standalone.kv.getStringSync("goat2:shell-cursor:delayed")).toBeNull();

    // P2 #3: Standalone `createRustShellKvAdapter` preserves durable metadata on `clearAllAsync()` by default!
    await standalone.clearAllAsync();
    expect(fake.kv.get(CATALOG_METADATA_KEY)?.value).toBe(
      JSON.stringify({ schemaVersion: 2, hub: "v2-preserved" }),
    );
  });

  it("protects concurrent overlay puts against stale tombstones, merges overlapping Draft A + Draft B before notifying listeners, preserves late writes across post-sentinel hydration deferral, and never downgrades pending full clears", async () => {
    // 1. P1 #2 (stale tombstone vs concurrent overlay put) + P1 #3 (Draft A + Draft B overlap) + P2 #2 (listener sees merged drafts immediately).
    const fake = createFakeUnifiedNative();
    // Stale staging key absent from legacy DB with version=1 in Rust: would be tombstoned unless concurrently written in overlay!
    fake.kv.set("goat2:legacy-hot-shell-staging:v1", {
      key: "goat2:legacy-hot-shell-staging:v1",
      value: JSON.stringify([CATALOG_METADATA_KEY]),
      version: 1,
      updatedAtMs: 1_700_000_000_000,
      expiresAtMs: null,
    });
    fake.kv.set(CATALOG_METADATA_KEY, {
      key: CATALOG_METADATA_KEY,
      value: "{\"schemaVersion\":2,\"v\":\"stale-v1\"}",
      version: 1,
      updatedAtMs: 1_700_000_000_000,
      expiresAtMs: null,
    });
    const store = createActiveRustShellStore(fake.native);
    setActiveRustShellStore(store);

    scheduleHotShellComposerDraftWrite("env-ov:thr-a", "Draft A");
    let releaseSentinel!: () => void;
    fake.setDelayNextSyncDelta(new Promise<void>((resolve) => { releaseSentinel = resolve; }));

    const snapshotSeenByListener: Record<string, string> = {};
    const unsub = registerHotShellBackendInstalledHook(() => {
      Object.assign(snapshotSeenByListener, readHotShellSnapshotSync()?.composerDrafts ?? {});
    });

    const migPromise = migrateLegacyHotShellToRust({
      native: fake.native,
      kvAdapter: store.kvAdapter,
      openLegacyDb: () => null,
    });
    // Concurrent catalog update before sentinel resolves (hits stale tombstone race) + Draft B arriving mid-sentinel!
    await Promise.resolve();
    defaultHotShellKvStore.setStringSync(CATALOG_METADATA_KEY, "{\"schemaVersion\":2,\"v\":\"latest\"}");
    scheduleHotShellComposerDraftWrite("env-ov:thr-b", "Draft B");
    releaseSentinel();

    const res = await migPromise;
    unsub();
    expect(res.status).toBe("migrated");
    // P1 #2: Catalog survived in BOTH L0 AND Rust storage!
    expect(defaultHotShellKvStore.getStringSync(CATALOG_METADATA_KEY)).toBe(
      "{\"schemaVersion\":2,\"v\":\"latest\"}",
    );
    expect(fake.kv.get(CATALOG_METADATA_KEY)?.value).toBe("{\"schemaVersion\":2,\"v\":\"latest\"}");
    // P1 #3 + P2 #2: BOTH Draft A and Draft B are merged AND visible to backend-installed listeners!
    expect(readHotShellSnapshotSync()?.composerDrafts["env-ov:thr-a"]).toBe("Draft A");
    expect(readHotShellSnapshotSync()?.composerDrafts["env-ov:thr-b"]).toBe("Draft B");
    expect(snapshotSeenByListener["env-ov:thr-a"]).toBe("Draft A");
    expect(snapshotSeenByListener["env-ov:thr-b"]).toBe("Draft B");

    // 2. P1 #4: Post-sentinel hydration deferral preserves late overlay writes & drafts until retry.
    resetHotShellStoreForTests();
    const fake2 = createFakeUnifiedNative();
    let deferHydrateOnce = true;
    const hydrationDeferringNative: RustShellStoreNative = {
      ...fake2.native,
      getKvBatch: async (keys, now) => {
        if (deferHydrateOnce && fake2.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)) {
          deferHydrateOnce = false;
          fake2.setStatus({ phase: "paused", generation: 1 });
        }
        return fake2.native.getKvBatch(keys, now);
      },
    };
    const store2 = createActiveRustShellStore(hydrationDeferringNative);
    setActiveRustShellStore(store2);
    scheduleHotShellComposerDraftWrite("env-hyd:thr-late", "Survive post-sentinel deferral");
    const firstHydrate = await migrateLegacyHotShellToRust({
      native: hydrationDeferringNative,
      kvAdapter: store2.kvAdapter,
      openLegacyDb: () => null,
    });
    expect(firstHydrate.status).toBe("deferred");
    expect(fake2.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)).toBe(true);
    // Add another late write while waiting for retry!
    defaultHotShellKvStore.setStringSync("late:after-sentinel", "still-here");
    fake2.setStatus({ phase: "active", generation: 2 });
    const retryHydrate = await migrateLegacyHotShellToRust({
      native: hydrationDeferringNative,
      kvAdapter: store2.kvAdapter,
      openLegacyDb: () => null,
    });
    expect(retryHydrate.status).toBe("already-migrated");
    expect(readHotShellSnapshotSync()?.composerDrafts["env-hyd:thr-late"]).toBe(
      "Survive post-sentinel deferral",
    );
    expect(fake2.kv.get("late:after-sentinel")?.value).toBe("still-here");

    // 3. P1 #6: Deferred full environment purge must NEVER be downgraded by `saveBaseline(env, null)`,
    //    and a deferred manifest-only clear must immediately hide `loadCursor(env)`.
    const persistence = await selectRustShellPersistence({
      resolveNative: async () => fake2.native,
      fallback: { loadCursor: () => null, saveCursor: () => undefined },
      kv: defaultHotShellKvStore,
      appState: () => "active",
      validateCursor: (raw) =>
        typeof raw === "object" && raw !== null && "epoch" in raw && "cardSeq" in raw
          ? (raw as { epoch: string; cardSeq: number })
          : null,
    });
    await persistence.saveBaseline?.("env-purge", {
      cursor: { epoch: "ep-1", cardSeq: 9 },
      cards: [
        { id: "c1", projectId: "p1", title: "Purge me", updatedAt: "2026-12-18T12:00:00.000Z", archivedAt: null },
      ] as unknown as PersistedRustShellBaseline["cards"],
    });
    expect(fake2.cards.size).toBe(1);

    // Defer full clear, then call `saveBaseline(env, null)` while still deferred, then resume + flushPending!
    fake2.setDeferAfterCalls(0, "paused-on-purge");
    await expect(
      clearActiveRustShellEnvironment("env-purge", async () => fake2.native),
    ).rejects.toThrow();
    await persistence.saveBaseline?.("env-purge", null);
    expect(await persistence.loadCursor("env-purge")).toBeNull();
    fake2.setDeferAfterCalls(null);
    await getActiveRustShellStore()!.cardSync.flushPending();
    expect(getActiveRustShellStore()!.cardSync.pendingCount()).toBe(0);
    expect(fake2.cards.size).toBe(0);

    // Separate environment: deferred manifest-only clear hides old cursor immediately until retry!
    await persistence.saveBaseline?.("env-manifest-def", {
      cursor: { epoch: "ep-2", cardSeq: 3 },
      cards: [
        { id: "c2", projectId: "p1", title: "Keep live card", updatedAt: "2026-12-18T12:00:00.000Z", archivedAt: null },
      ] as unknown as PersistedRustShellBaseline["cards"],
    });
    fake2.setDeferAfterCalls(0, "paused-on-manifest");
    await persistence.saveBaseline?.("env-manifest-def", null);
    expect(await persistence.loadCursor("env-manifest-def")).toBeNull();
    fake2.setDeferAfterCalls(null);
    await getActiveRustShellStore()!.cardSync.flushPending();
    expect(await persistence.loadCursor("env-manifest-def")).toBeNull();
    expect(fake2.cards.size).toBe(1);
  });

  it("preserves overlay across repeated inactive post-sentinel retries, marks legacy DB on already-migrated retry, and preserves Draft A when Draft B flushes during hydration", async () => {
    // 1. P1 #1 (repeated inactive post-sentinel retry) + P1 #2 (legacy DB marked on retry).
    resetHotShellStoreForTests();
    const fake = createFakeUnifiedNative();
    let deferOnce = true;
    const native: RustShellStoreNative = {
      ...fake.native,
      getKvBatch: async (keys, now) => {
        if (deferOnce && fake.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)) {
          deferOnce = false;
          fake.setStatus({ phase: "paused", generation: 1 });
        }
        return fake.native.getKvBatch(keys, now);
      },
    };
    const store = createActiveRustShellStore(native);
    setActiveRustShellStore(store);

    // Attempt 1: sentinel commits, hydration defers (while native transitions to paused).
    const r1 = await migrateLegacyHotShellToRust({
      native,
      kvAdapter: store.kvAdapter,
      openLegacyDb: () => null,
    });
    expect(r1.status).toBe("deferred");
    defaultHotShellKvStore.setStringSync(CATALOG_METADATA_KEY, "{\"schemaVersion\":2,\"keep\":true}");
    scheduleHotShellComposerDraftWrite("env-rep:d", "Keep across repeated deferrals");

    // Attempt 2: immediate retry while STILL paused — MUST NOT cancel the preserved overlay!
    const r2 = await migrateLegacyHotShellToRust({
      native,
      kvAdapter: store.kvAdapter,
      openLegacyDb: () => null,
    });
    expect(r2.status).toBe("deferred");

    // Attempt 3: active resume with an unmarked legacy DB — commits preserved catalog + draft AND marks legacy DB!
    const unmarkedLegacy = openLegacySqliteDb();
    createSqliteSyncKvBackend(unmarkedLegacy.adapter).setStringSync(
      PEN_TRANSPORT_STORAGE_KEY,
      JSON.stringify({ v: 1, configured: "rust", pendingActivation: false, crashes: 0, rolledBackAtMs: null }),
    );
    let wroteMigratedMarker = false;
    const trackedLegacyAdapter: SyncSqliteDatabaseLike = {
      ...unmarkedLegacy.adapter,
      runSync: (sql, ...params) => {
        if (params.includes(LEGACY_DB_MIGRATED_MARKER_KEY)) wroteMigratedMarker = true;
        return unmarkedLegacy.adapter.runSync(sql, ...params);
      },
    };
    fake.setStatus({ phase: "active", generation: 2 });
    const r3 = await migrateLegacyHotShellToRust({
      native,
      kvAdapter: store.kvAdapter,
      openLegacyDb: () => trackedLegacyAdapter,
    });
    expect(r3.status).toBe("already-migrated");
    expect(fake.kv.get(CATALOG_METADATA_KEY)?.value).toBe("{\"schemaVersion\":2,\"keep\":true}");
    expect(readHotShellSnapshotSync()?.composerDrafts["env-rep:d"]).toBe(
      "Keep across repeated deferrals",
    );
    // P1 #2: Legacy DB received `LEGACY_DB_MIGRATED_MARKER_KEY` before close!
    expect(wroteMigratedMarker).toBe(true);
    expect(unmarkedLegacy.closed()).toBe(true);

    // 2. P1 #3: Flushing Draft B via `flushHotShellComposerDraftWrites()` during post-sentinel hydration preserves Draft A!
    resetHotShellStoreForTests();
    const fake3 = createFakeUnifiedNative();
    let flushedDraftB = false;
    const flushMidHydrationNative: RustShellStoreNative = {
      ...fake3.native,
      getKvBatch: async (keys, now) => {
        if (!flushedDraftB && fake3.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)) {
          flushedDraftB = true;
          scheduleHotShellComposerDraftWrite("env-flush:b", "B");
          await flushHotShellComposerDraftWrites();
        }
        return fake3.native.getKvBatch(keys, now);
      },
    };
    const store3 = createActiveRustShellStore(flushMidHydrationNative);
    setActiveRustShellStore(store3);
    scheduleHotShellComposerDraftWrite("env-flush:a", "A");
    const rFlush = await migrateLegacyHotShellToRust({
      native: flushMidHydrationNative,
      kvAdapter: store3.kvAdapter,
      openLegacyDb: () => null,
    });
    expect(rFlush.status).toBe("migrated");
    expect(readHotShellSnapshotSync()?.composerDrafts).toEqual({
      "env-flush:a": "A",
      "env-flush:b": "B",
    });
    const persistedSnap = JSON.parse(fake3.kv.get(HOT_SHELL_SNAPSHOT_KEY)!.value) as {
      readonly composerDrafts: Record<string, string>;
    };
    expect(persistedSnap.composerDrafts).toEqual({
      "env-flush:a": "A",
      "env-flush:b": "B",
    });

    // 3. P1 #1 (Launch #2 flushes Draft B during hydration without wiping persisted Draft A) +
    //    P1 #2 (Draft A in sentinel, Draft B flushed during sentinel, Draft C flushed during hydration -> A+B+C!).
    resetHotShellStoreForTests();
    const fakeL2 = createFakeUnifiedNative();
    const sL1 = createActiveRustShellStore(fakeL2.native);
    setActiveRustShellStore(sL1);
    scheduleHotShellComposerDraftWrite("env-abc:a", "A");
    let releaseSentinelAbc!: () => void;
    fakeL2.setDelayNextSyncDelta(new Promise<void>((r) => { releaseSentinelAbc = r; }));
    let flushedC = false;
    const abcNative: RustShellStoreNative = {
      ...fakeL2.native,
      getKvBatch: async (keys, now) => {
        if (!flushedC && fakeL2.kv.has(LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY)) {
          flushedC = true;
          scheduleHotShellComposerDraftWrite("env-abc:c", "C");
          await flushHotShellComposerDraftWrites();
        }
        return fakeL2.native.getKvBatch(keys, now);
      },
    };
    const sAbc = createActiveRustShellStore(abcNative);
    setActiveRustShellStore(sAbc);
    const migAbc = migrateLegacyHotShellToRust({
      native: abcNative,
      kvAdapter: sAbc.kvAdapter,
      openLegacyDb: () => null,
    });
    await Promise.resolve();
    scheduleHotShellComposerDraftWrite("env-abc:b", "B");
    await flushHotShellComposerDraftWrites();
    releaseSentinelAbc();
    expect((await migAbc).status).toBe("migrated");
    expect(readHotShellSnapshotSync()?.composerDrafts).toEqual({
      "env-abc:a": "A",
      "env-abc:b": "B",
      "env-abc:c": "C",
    });

    // Simulate Launch #2 on the same persisted Rust store, flushing Draft D during Launch #2 hydration:
    resetHotShellStoreForTests();
    let flushedD = false;
    const launch2Native: RustShellStoreNative = {
      ...fakeL2.native,
      getKvBatch: async (keys, now) => {
        if (!flushedD) {
          flushedD = true;
          scheduleHotShellComposerDraftWrite("env-abc:d", "D");
          await flushHotShellComposerDraftWrites();
        }
        return fakeL2.native.getKvBatch(keys, now);
      },
    };
    const sL2 = createActiveRustShellStore(launch2Native);
    setActiveRustShellStore(sL2);
    const l2Res = await migrateLegacyHotShellToRust({
      native: launch2Native,
      kvAdapter: sL2.kvAdapter,
      openLegacyDb: () => null,
    });
    expect(l2Res.status).toBe("already-migrated");
    expect(readHotShellSnapshotSync()?.composerDrafts).toEqual({
      "env-abc:a": "A",
      "env-abc:b": "B",
      "env-abc:c": "C",
      "env-abc:d": "D",
    });
    const l2Persisted = JSON.parse(fakeL2.kv.get(HOT_SHELL_SNAPSHOT_KEY)!.value) as {
      readonly composerDrafts: Record<string, string>;
    };
    expect(l2Persisted.composerDrafts).toEqual({
      "env-abc:a": "A",
      "env-abc:b": "B",
      "env-abc:c": "C",
      "env-abc:d": "D",
    });

    // 4. P1 #1 (Launch #2 paused BEFORE sentinel read loses Draft B) + P1 #2 (valid >128 KiB UTF-8 snapshot with 20x7000-char drafts survives hydration + Draft B merge).
    resetHotShellStoreForTests();
    const fakeLarge = createFakeUnifiedNative();
    const sLarge1 = createActiveRustShellStore(fakeLarge.native);
    setActiveRustShellStore(sLarge1);
    await migrateLegacyHotShellToRust({
      native: fakeLarge.native,
      kvAdapter: sLarge1.kvAdapter,
      openLegacyDb: () => null,
    });
    for (let i = 0; i < 20; i += 1) {
      scheduleHotShellComposerDraftWrite(`env-big:d${i}`, `d${i}:` + "x".repeat(7_000));
    }
    await flushHotShellComposerDraftWrites();
    await sLarge1.kvAdapter.drainInFlight();
    const bigRaw = fakeLarge.kv.get(HOT_SHELL_SNAPSHOT_KEY)?.value ?? "";
    expect(bigRaw.length).toBeGreaterThan(135_000);

    // Simulate Launch #2 starting PAUSED (fails startGuard BEFORE sentinel read!):
    resetHotShellStoreForTests();
    fakeLarge.setStatus({ phase: "paused", generation: 1 });
    const sLarge2 = createActiveRustShellStore(fakeLarge.native);
    setActiveRustShellStore(sLarge2);
    const pausedAttempt = await migrateLegacyHotShellToRust({
      native: fakeLarge.native,
      kvAdapter: sLarge2.kvAdapter,
      openLegacyDb: () => null,
    });
    expect(pausedAttempt.status).toBe("deferred");
    // Flush Draft B while still paused before resume!
    scheduleHotShellComposerDraftWrite("env-big:late-b", "Late B while paused");
    await flushHotShellComposerDraftWrites();

    // Resume active -> hydrates >135 KiB snapshot from Rust AND merges Late B on top of all 20 drafts!
    fakeLarge.setStatus({ phase: "active", generation: 2 });
    const resumedAttempt = await migrateLegacyHotShellToRust({
      native: fakeLarge.native,
      kvAdapter: sLarge2.kvAdapter,
      openLegacyDb: () => null,
    });
    expect(resumedAttempt.status).toBe("already-migrated");
    const mergedDrafts = readHotShellSnapshotSync()?.composerDrafts ?? {};
    expect(mergedDrafts["env-big:late-b"]).toBe("Late B while paused");
    expect(mergedDrafts["env-big:d0"]?.length).toBe(7_003);
    expect(mergedDrafts["env-big:d19"]?.length).toBe(7_004);
    expect(Object.keys(mergedDrafts).length).toBe(21);

    // 5. Round 7 P1: Bootstrap writes survive BOTH a thrown SQLITE_BUSY sentinel read AND a delayed `native.start()`.
    resetHotShellStoreForTests();
    const fakeBusyRetry = createFakeUnifiedNative();
    const sInit = createActiveRustShellStore(fakeBusyRetry.native);
    setActiveRustShellStore(sInit);
    await migrateLegacyHotShellToRust({
      native: fakeBusyRetry.native,
      kvAdapter: sInit.kvAdapter,
      openLegacyDb: () => null,
    });
    updateHotShellComposerDraftSync("env-boot:a", "A");
    await sInit.kvAdapter.drainInFlight();

    // Launch #2 via lazy facade: delayed `native.start()` + paused start + injected SQLITE_BUSY sentinel throw -> retry succeeds!
    resetHotShellStoreForTests();
    setActiveRustShellStore(null);
    let releaseStart!: () => void;
    let markStartEntered!: () => void;
    const startEntered = new Promise<void>((r) => { markStartEntered = r; });
    let holdStartOnce = true;
    let throwSentinelOnce = false;
    fakeBusyRetry.setStatus({ phase: "paused", generation: 1 });
    const flakyNative: RustShellStoreNative = {
      ...fakeBusyRetry.native,
      start: async () => {
        if (holdStartOnce) {
          holdStartOnce = false;
          markStartEntered();
          await new Promise<void>((r) => { releaseStart = r; });
        }
        return fakeBusyRetry.native.start();
      },
      getKv: async (key, now) => {
        if (throwSentinelOnce && key === LEGACY_HOT_SHELL_MIGRATION_SENTINEL_KEY) {
          throwSentinelOnce = false;
          throw new Error("SQLITE_BUSY: transient sentinel lock");
        }
        return fakeBusyRetry.native.getKv(key, now);
      },
    };
    const lazy = createLazyLaunchRustShellPersistence({
      resolveNative: async () => flakyNative,
      fallback: { loadCursor: () => null, saveCursor: () => undefined },
      kv: defaultHotShellKvStore,
      validateCursor: () => null,
      appState: () => "active",
      openLegacyDb: () => null,
    });
    const firstReadyP = lazy.ensureRustHotShellReady();
    await startEntered;
    // Flush draft C BEFORE `native.start()` resolves!
    scheduleHotShellComposerDraftWrite("env-boot:c", "C during native.start");
    await flushHotShellComposerDraftWrites();
    releaseStart();
    expect(await firstReadyP).toBe(false);

    // While paused, flush draft B and write `resume-retired:"env-boot"`:
    scheduleHotShellComposerDraftWrite("env-boot:b", "B while paused");
    await flushHotShellComposerDraftWrites();
    defaultHotShellKvStore.setStringSync("resume-retired:\"env-boot\"", "1");

    // Resume with one injected SQLITE_BUSY sentinel throw -> readiness still false, overlay preserved!
    fakeBusyRetry.setStatus({ phase: "active", generation: 2 });
    throwSentinelOnce = true;
    expect(await lazy.ensureRustHotShellReady()).toBe(false);

    // Final retry succeeds -> A, B, C, AND `resume-retired:"env-boot"` ALL survive in L0 AND Rust!
    expect(await lazy.ensureRustHotShellReady()).toBe(true);
    expect(readHotShellSnapshotSync()?.composerDrafts).toEqual({
      "env-boot:a": "A",
      "env-boot:b": "B while paused",
      "env-boot:c": "C during native.start",
    });
    expect(fakeBusyRetry.kv.get("resume-retired:\"env-boot\"")?.value).toBe("1");
    expect(resumeCacheBlocked("env-boot")).toBe(true);
  });
});
