import { DatabaseSync } from "node:sqlite";
import { beforeEach, describe, expect, it } from "vite-plus/test";

import {
  HOT_SHELL_JOURNAL_SIZE_LIMIT_BYTES,
  HOT_SHELL_KV_MAX_BYTES,
  HOT_SHELL_MAX_BYTES,
  HOT_SHELL_MAX_CARDS,
  HOT_SHELL_MAX_MACHINES,
  HOT_SHELL_SCHEMA_VERSION,
  HOT_SHELL_SNAPSHOT_KEY,
  clearHotShellSnapshotSync,
  createHotShellStore,
  createSqliteSyncKvBackend,
  isDurableHotShellStorageAvailable,
  planHotShellEviction,
  readHotShellSnapshotSync,
  resetHotShellStoreForTests,
  trimHotShellStorage,
  updateHotShellComposerDraftSync,
  utf8ByteLength,
  writeHotShellSnapshotSync,
  type CompactMachineSummary,
  type HotShellCardSummary,
  type HotShellSnapshot,
  type SyncSqliteDatabaseLike,
} from "./hot-shell-store";

function makeMachine(index: number): CompactMachineSummary {
  return {
    id: `machine-${index}`,
    name: `Host ${index}`,
    status: index === 0 ? "online" : "sleeping",
    route: index === 0 ? "direct" : "via-home",
    waiting: index % 3,
    running: index % 2,
    unread: index % 4,
    lastActivityMs: 1_700_000_000_000 + index * 1_000,
    summarySeq: index + 1,
  };
}

function makeCard(
  index: number,
  status: HotShellCardSummary["status"] = "active",
  preview?: string,
): HotShellCardSummary {
  return {
    environmentId: `machine-${index % 30}`,
    threadId: `thread-${index}`,
    projectId: `project-${index % 5}`,
    title: `Thread ${index}`,
    status,
    updatedAtMs: 1_700_000_000_000 + index * 100,
    ...(preview !== undefined ? { preview } : {}),
  };
}

function makeSnapshot(overrides: Partial<HotShellSnapshot> = {}): HotShellSnapshot {
  return {
    schemaVersion: HOT_SHELL_SCHEMA_VERSION,
    savedAt: 1_700_000_050_000,
    lastRoute: "Home",
    activeMachineId: "machine-0",
    machines: Array.from({ length: 30 }, (_, index) => makeMachine(index)),
    cards: Array.from({ length: 50 }, (_, index) => makeCard(index)),
    pinnedBots: [
      {
        environmentId: "machine-0",
        botId: "main",
        name: "GOAT",
        pinned: true,
        unreadCount: 2,
      },
    ],
    inboxCounts: { needsYou: 3, unread: 7, pendingApprovals: 1 },
    cursors: { "machine-0": "seq:42", "machine-1": "seq:18" },
    composerDrafts: { "machine-0:thread-1": "Follow up on tests" },
    outboxCount: 1,
    ...overrides,
  };
}

function openNodeSqliteSync(): {
  readonly db: DatabaseSync;
  readonly adapter: SyncSqliteDatabaseLike;
} {
  const db = new DatabaseSync(":memory:");
  const adapter: SyncSqliteDatabaseLike = {
    execSync: (sql) => {
      db.exec(sql);
    },
    getFirstSync: <T>(sql: string, ...params: ReadonlyArray<string | number>) => {
      const row = db.prepare(sql).get(...params);
      return (row ?? null) as T | null;
    },
    runSync: (sql, ...params) => db.prepare(sql).run(...params),
  };
  return { db, adapter };
}

describe("hot-shell-store (L1 synchronous snapshot)", () => {
  beforeEach(() => {
    resetHotShellStoreForTests();
  });

  const retiredKey = "goat.mobile.part12.v1";

  it.each([
    JSON.stringify({
      overrides: { "mobile.conversationCache": "off" },
      killed: "crash-loop",
      pendingLaunches: 2,
      trace: true,
    }),
    "{invalid",
  ])("discards retired performance preferences on upgrade without touching other keys (%#)", (record) => {
    const { db, adapter } = openNodeSqliteSync();
    try {
      const previous = createSqliteSyncKvBackend(adapter);
      previous.setStringSync(retiredKey, record);
      previous.setStringSync(HOT_SHELL_SNAPSHOT_KEY, "keep");
      const upgraded = createSqliteSyncKvBackend(adapter);
      expect(upgraded.getStringSync(retiredKey)).toBeNull();
      expect(upgraded.getStringSync(HOT_SHELL_SNAPSHOT_KEY)).toBe("keep");
    } finally {
      db.close();
    }
  });

  it("keeps SQLite usable and retries on the next open when preference cleanup is refused", () => {
    const { db, adapter } = openNodeSqliteSync();
    try {
      createSqliteSyncKvBackend(adapter).setStringSync(retiredKey, "{}");
      db.exec("CREATE TRIGGER refuse_delete BEFORE DELETE ON hot_shell_kv BEGIN SELECT RAISE(ABORT, 'busy'); END");
      const upgraded = createSqliteSyncKvBackend(adapter);
      expect(upgraded.getStringSync(retiredKey)).toBe("{}");
      upgraded.setStringSync("other", "keep");
      db.exec("DROP TRIGGER refuse_delete");
      const reopened = createSqliteSyncKvBackend(adapter);
      expect(reopened.getStringSync(retiredKey)).toBeNull();
      expect(reopened.getStringSync("other")).toBe("keep");
    } finally {
      db.close();
    }
  });

  it("round-trips a 30-machine, 50-card snapshot synchronously via SQLite JSI contract in < 100ms", () => {
    const { db, adapter } = openNodeSqliteSync();
    try {
      const store = createHotShellStore(createSqliteSyncKvBackend(adapter));
      const input = makeSnapshot();

      const writeResult = store.writeHotShellSnapshotSync(input);
      expect(writeResult.bytes).toBeLessThanOrEqual(HOT_SHELL_MAX_BYTES);

      const startedAt = performance.now();
      const loaded = store.readHotShellSnapshotSync();
      const elapsedMs = performance.now() - startedAt;

      expect(loaded).toEqual(writeResult.snapshot);
      expect(loaded?.machines).toHaveLength(30);
      expect(loaded?.cards).toHaveLength(50);
      expect(elapsedMs).toBeLessThan(100);
    } finally {
      db.close();
    }
  });

  it("enforces <= 30 machines, <= 50 prioritized cards, and <= 256 KiB byte budget", () => {
    const oversizedDrafts: Record<string, string> = {};
    for (let index = 0; index < 40; index += 1) {
      oversizedDrafts[`machine-0:thread-${index}`] = "x".repeat(12_000);
    }
    const input = makeSnapshot({
      machines: Array.from({ length: 45 }, (_, index) => makeMachine(index)),
      cards: [
        ...Array.from({ length: 60 }, (_, index) => makeCard(index, "idle", "p".repeat(180))),
        makeCard(999, "pinned", "important pinned thread"),
        makeCard(998, "waiting", "needs approval"),
      ],
      composerDrafts: oversizedDrafts,
    });

    const result = writeHotShellSnapshotSync(input);
    expect(result.bytes).toBeLessThanOrEqual(HOT_SHELL_MAX_BYTES);
    expect(result.snapshot.machines).toHaveLength(HOT_SHELL_MAX_MACHINES);
    expect(result.snapshot.cards.length).toBeLessThanOrEqual(HOT_SHELL_MAX_CARDS);
    expect(result.snapshot.cards[0]?.threadId).toBe("thread-999");
    expect(result.snapshot.cards[1]?.threadId).toBe("thread-998");

    const loaded = readHotShellSnapshotSync();
    expect(loaded).not.toBeNull();
    expect(utf8ByteLength(JSON.stringify(loaded))).toBeLessThanOrEqual(HOT_SHELL_MAX_BYTES);
  });

  it("returns null on corrupt or future-version snapshots without throwing", () => {
    const store = resetHotShellStoreForTests();
    store.kv.setStringSync(HOT_SHELL_SNAPSHOT_KEY, "{broken-json");
    expect(readHotShellSnapshotSync()).toBeNull();

    store.kv.setStringSync(HOT_SHELL_SNAPSHOT_KEY, JSON.stringify({ schemaVersion: 99 }));
    expect(readHotShellSnapshotSync()).toBeNull();

    writeHotShellSnapshotSync(makeSnapshot());
    expect(readHotShellSnapshotSync()).not.toBeNull();
    clearHotShellSnapshotSync();
    expect(readHotShellSnapshotSync()).toBeNull();
  });

  it("reports durable storage availability accurately and syncs composer drafts", () => {
    resetHotShellStoreForTests();
    expect(isDurableHotShellStorageAvailable()).toBe(false);

    resetHotShellStoreForTests(undefined, { durable: true });
    expect(isDurableHotShellStorageAvailable()).toBe(true);

    updateHotShellComposerDraftSync("machine-0:thread-1", "Draft typed during hydration");
    expect(readHotShellSnapshotSync()?.composerDrafts["machine-0:thread-1"]).toBe(
      "Draft typed during hydration",
    );

    updateHotShellComposerDraftSync("machine-0:thread-1", "");
    expect(readHotShellSnapshotSync()?.composerDrafts["machine-0:thread-1"]).toBeUndefined();
  });

  it("forwards flushBatchSync on defaultHotShellKvStore, skips caching >4 KiB payloads, and fences async completion against clearAllSync and sync overwrites", async () => {
    const rows = new Map<string, string>();
    let runSyncCount = 0;
    let getFirstSyncCount = 0;
    let releaseAsync: (() => void) | null = null;
    const mockDb = {
      execSync: () => {},
      getFirstSync: <T,>(_sql: string, ...params: ReadonlyArray<unknown>): T | null => {
        getFirstSyncCount += 1;
        const value = rows.get(String(params[0] ?? ""));
        return (value === undefined ? null : { value }) as T | null;
      },
      runSync: (sql: string, ...params: ReadonlyArray<unknown>) => {
        runSyncCount += 1;
        if (sql.startsWith("INSERT INTO hot_shell_kv")) {
          for (let i = 0; i + 2 < params.length; i += 3) {
            rows.set(String(params[i]), String(params[i + 1]));
          }
        } else if (sql.startsWith("DELETE FROM hot_shell_kv WHERE key =")) {
          rows.delete(String(params[0]));
        } else if (sql.startsWith("DELETE FROM hot_shell_kv WHERE key IN")) {
          for (const p of params) rows.delete(String(p));
        } else if (sql === "DELETE FROM hot_shell_kv") {
          rows.clear();
        }
      },
      runAsync: async (sql: string, ...params: ReadonlyArray<unknown>) => {
        await new Promise<void>((resolve) => {
          releaseAsync = resolve;
        });
        if (sql.startsWith("INSERT INTO hot_shell_kv")) {
          for (let i = 0; i + 2 < params.length; i += 3) {
            rows.set(String(params[i]), String(params[i + 1]));
          }
        }
      },
    };

    const backend = createSqliteSyncKvBackend(mockDb);
    resetHotShellStoreForTests(backend, { durable: true });
    const { defaultHotShellKvStore } = await import("./hot-shell-store");
    try {
      runSyncCount = 0;
      const entries = Array.from({ length: 25 }, (_, i) => [`k:${i}`, `v:${i}`] as const);
      defaultHotShellKvStore.flushBatchSync?.(entries);
      expect(runSyncCount).toBe(1);

      // Large (> 4 KiB) values must not be pinned in the L0 read cache.
      const largePayload = "x".repeat(5_000);
      defaultHotShellKvStore.setStringSync("large:baseline", largePayload);
      getFirstSyncCount = 0;
      expect(defaultHotShellKvStore.getStringSync("large:baseline")).toBe(largePayload);
      expect(defaultHotShellKvStore.getStringSync("large:baseline")).toBe(largePayload);
      expect(getFirstSyncCount).toBe(2);

      // Delayed flushBatchAsync completion after clearAllSync must NOT re-populate stale data in L0 cache.
      const pendingClearRace = defaultHotShellKvStore.flushBatchAsync?.([["k:clear", "stale"]]);
      expect(releaseAsync).not.toBeNull();
      defaultHotShellKvStore.clearAllSync();
      rows.clear();
      if (releaseAsync !== null) {
        (releaseAsync as () => void)();
        releaseAsync = null;
      }
      await pendingClearRace;
      // Clear rows to simulate the clear winning in storage; L0 cache must not serve "stale".
      rows.delete("k:clear");
      expect(defaultHotShellKvStore.getStringSync("k:clear")).toBeNull();

      // Delayed flushBatchAsync completion after a newer sync write must NOT clobber the newer cached value.
      const pendingOverwriteRace = defaultHotShellKvStore.flushBatchAsync?.([["k:ver", "old"]]);
      expect(releaseAsync).not.toBeNull();
      defaultHotShellKvStore.setStringSync("k:ver", "new");
      if (releaseAsync !== null) {
        (releaseAsync as () => void)();
        releaseAsync = null;
      }
      await pendingOverwriteRace;
      expect(defaultHotShellKvStore.getStringSync("k:ver")).toBe("new");
    } finally {
      resetHotShellStoreForTests();
    }
  });
});

describe("hot-shell storage bounds", () => {
  async function fileStore() {
    const { mkdtempSync, rmSync, statSync, existsSync } = await import("node:fs");
    const { tmpdir } = await import("node:os");
    const { join } = await import("node:path");
    const folder = mkdtempSync(join(tmpdir(), "goat-hot-shell-"));
    const file = join(folder, "goat-hot-shell.db");
    const db = new DatabaseSync(file);
    const adapter: SyncSqliteDatabaseLike = {
      execSync: (sql) => {
        db.exec(sql);
      },
      getFirstSync: <T>(sql: string, ...params: ReadonlyArray<string | number>) =>
        (db.prepare(sql).get(...params) ?? null) as T | null,
      getAllSync: <T>(sql: string, ...params: ReadonlyArray<string | number>) =>
        db.prepare(sql).all(...params) as Array<T>,
      runSync: (sql, ...params) => db.prepare(sql).run(...params),
    };
    return {
      db,
      kv: createSqliteSyncKvBackend(adapter),
      walBytes: () => (existsSync(file + "-wal") ? statSync(file + "-wal").size : 0),
      remove: () => {
        if (db.isOpen) db.close();
        rmSync(folder, { recursive: true, force: true });
      },
    };
  }

  it("bounds the WAL and page cache and turns on incremental auto-vacuum", async () => {
    const store = await fileStore();
    try {
      expect(HOT_SHELL_JOURNAL_SIZE_LIMIT_BYTES).toBe(2 * 1024 * 1024);
      expect(store.db.prepare("PRAGMA journal_size_limit").get()).toMatchObject({
        journal_size_limit: 2 * 1024 * 1024,
      });
      expect(store.db.prepare("PRAGMA cache_size").get()).toMatchObject({ cache_size: -2000 });
      expect(store.db.prepare("PRAGMA auto_vacuum").get()).toMatchObject({ auto_vacuum: 2 });
    } finally {
      store.remove();
    }
  });

  it("evicts cache entries past 6 MiB, cheapest first, and never preferences or revocation records", async () => {
    expect(HOT_SHELL_KV_MAX_BYTES).toBe(6 * 1024 * 1024);
    const store = await fileStore();
    try {
      const { kv, db } = store;
      const at = (key: string, updatedAt: number) =>
        db.prepare("UPDATE hot_shell_kv SET updated_at = ? WHERE key = ?").run(updatedAt, key);
      const mib = "x".repeat(1024 * 1024);
      // Kept: preferences, drafts, display revocation epochs and query fences, the display index.
      kv.setStringSync("goat.catalog.metadata.v2", mib);
      kv.setStringSync('display:v1:epoch:"env-a"', "3");
      kv.setStringSync("display:v1", "[]");
      // Evictable cache entries, oldest first within each kind.
      kv.setStringSync('display:v1["env-a","diff"]', mib);
      at('display:v1["env-a","diff"]', 5);
      kv.setStringSync("artifacts:v1:env-a:text:art:v1:sha", mib);
      at("artifacts:v1:env-a:text:art:v1:sha", 6);
      kv.setStringSync("goat2:thread-baseline:env-a:thr-1", mib);
      kv.setStringSync("goat2:thread-cursor:env-a:thr-1", "{}");
      at("goat2:thread-baseline:env-a:thr-1", 1);
      kv.setStringSync("goat2:thread-baseline:env-a:channel-bot:main", mib);
      kv.setStringSync("goat2:thread-cursor:env-a:channel-bot:main", "{}");
      at("goat2:thread-baseline:env-a:channel-bot:main", 0);
      kv.setStringSync(
        "goat2:thread-baseline-index",
        JSON.stringify([["env-a:channel-bot:main", 1, 1], ["env-a:thr-1", 1, 0]]),
      );
      kv.setStringSync("goat2:shell-index:env-b", mib);
      kv.setStringSync("goat2:shell-index:env-b:0", mib);
      kv.setStringSync("goat2:shell-cursor:env-b", "{}");
      at("goat2:shell-index:env-b", 0);

      // About 8 MiB: two units must go. Display copy and artifact text are cheapest.
      const first = kv.trimSync!();
      expect(first.bytesBefore).toBeGreaterThan(HOT_SHELL_KV_MAX_BYTES);
      expect(first.evictedKeys).toEqual(['display:v1["env-a","diff"]', "artifacts:v1:env-a:text:art:v1:sha"]);
      expect(kv.getStringSync('display:v1["env-a","diff"]')).toBeNull();
      expect(kv.getStringSync('display:v1:epoch:"env-a"')).toBe("3");
      expect(kv.getStringSync("display:v1")).toBe("[]");

      // A tighter budget reaches ordinary threads (with their cursor) before bots and shell indexes.
      const second = kv.trimSync!({ maxBytes: 4 * 1024 * 1024 + 4096 });
      expect(second.evictedKeys).toEqual(["goat2:thread-cursor:env-a:thr-1", "goat2:thread-baseline:env-a:thr-1"]);
      expect(kv.getStringSync("goat2:thread-cursor:env-a:thr-1")).toBeNull();
      expect(JSON.parse(kv.getStringSync("goat2:thread-baseline-index") ?? "[]")).toEqual([
        ["env-a:channel-bot:main", 1, 1],
      ]);

      // Then the bot conversation, then a whole shell index with its chunks and cursor.
      const third = kv.trimSync!({ maxBytes: 1024 * 1024 + 4096 });
      expect(third.evictedKeys).toEqual([
        "goat2:thread-cursor:env-a:channel-bot:main",
        "goat2:thread-baseline:env-a:channel-bot:main",
        "goat2:shell-cursor:env-b",
        "goat2:shell-index:env-b",
        "goat2:shell-index:env-b:0",
      ]);
      expect(kv.getStringSync("goat2:shell-index:env-b:0")).toBeNull();
      expect(kv.getStringSync("goat.catalog.metadata.v2")).toBe(mib);
    } finally {
      store.remove();
    }
  });

  it("folds the WAL back into the file and returns free pages on trim", async () => {
    const store = await fileStore();
    try {
      const payload = "y".repeat(64 * 1024);
      for (let i = 0; i < 64; i++) store.kv.setStringSync("goat2:thread-baseline:env:thr-" + i, payload);
      for (let i = 0; i < 64; i++) store.kv.deleteKeySync("goat2:thread-baseline:env:thr-" + i);
      expect(store.walBytes()).toBeGreaterThan(0);
      const free = () => (store.db.prepare("PRAGMA freelist_count").get() as { freelist_count: number }).freelist_count;
      const before = free();
      expect(before).toBeGreaterThan(0);
      store.kv.trimSync!();
      expect(store.walBytes()).toBe(0);
      expect(free()).toBeLessThan(before);
    } finally {
      store.remove();
    }
  });

  it("has nothing to trim in memory", () => {
    resetHotShellStoreForTests();
    expect(trimHotShellStorage()).toBeNull();
  });

  it("plans whole units: a chunk without its header belongs to no index", () => {
    const plan = planHotShellEviction(
      [
        { key: "goat2:shell-index:env:with:colons", bytes: 10, updatedAt: 1 },
        { key: "goat2:shell-index:env:with:colons:0", bytes: 10, updatedAt: 1 },
        { key: "goat2:shell-baseline:env:with:colons", bytes: 10, updatedAt: 9 },
        { key: "unrelated:key", bytes: 1_000, updatedAt: 0 },
      ],
      1,
    );
    expect(plan.keys).toEqual([
      "goat2:shell-cursor:env:with:colons",
      "goat2:shell-index:env:with:colons",
      "goat2:shell-index:env:with:colons:0",
      "goat2:shell-baseline:env:with:colons",
    ]);
    expect(plan.bytes).toBe(30);
  });
});

describe("hot-shell trim failures and older files", () => {
  async function fileDb(options: { readonly withoutAutoVacuum?: boolean } = {}) {
    const { mkdtempSync, rmSync } = await import("node:fs");
    const { tmpdir } = await import("node:os");
    const { join } = await import("node:path");
    const folder = mkdtempSync(join(tmpdir(), "goat-hot-shell-trim-"));
    const db = new DatabaseSync(join(folder, "goat-hot-shell.db"));
    // A file written by an older version: its table exists before auto-vacuum was asked for.
    if (options.withoutAutoVacuum === true) {
      db.exec("CREATE TABLE hot_shell_kv (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL, updated_at INTEGER NOT NULL) WITHOUT ROWID");
    }
    const adapter: SyncSqliteDatabaseLike = {
      execSync: (sql) => {
        db.exec(sql);
      },
      getFirstSync: <T>(sql: string, ...params: ReadonlyArray<string | number>) =>
        (db.prepare(sql).get(...params) ?? null) as T | null,
      getAllSync: <T>(sql: string, ...params: ReadonlyArray<string | number>) =>
        db.prepare(sql).all(...params) as Array<T>,
      runSync: (sql, ...params) => db.prepare(sql).run(...params),
    };
    return {
      db,
      kv: createSqliteSyncKvBackend(adapter),
      remove: () => {
        if (db.isOpen) db.close();
        rmSync(folder, { recursive: true, force: true });
      },
    };
  }

  it("keeps a baseline listed in the index when its delete fails", async () => {
    const store = await fileDb();
    try {
      const { db, kv } = store;
      kv.setStringSync("goat2:thread-baseline:env-a:thr-1", "x".repeat(4096));
      kv.setStringSync("goat2:thread-cursor:env-a:thr-1", "{}");
      kv.setStringSync("goat2:thread-baseline-index", JSON.stringify([["env-a:thr-1", 4096, 0]]));
      db.exec(
        "CREATE TRIGGER refuse_delete BEFORE DELETE ON hot_shell_kv WHEN old.key GLOB 'goat2:thread-baseline:*' BEGIN SELECT RAISE(ABORT, 'busy'); END",
      );
      expect(() => kv.trimSync!({ maxBytes: 1024 })).toThrow();
      // Unpairing finds the baseline through the index: it must still be listed.
      expect(kv.getStringSync("goat2:thread-baseline:env-a:thr-1")).not.toBeNull();
      expect(JSON.parse(kv.getStringSync("goat2:thread-baseline-index") ?? "[]")).toEqual([
        ["env-a:thr-1", 4096, 0],
      ]);
      db.exec("DROP TRIGGER refuse_delete");
      kv.trimSync!({ maxBytes: 1024 });
      expect(kv.getStringSync("goat2:thread-baseline:env-a:thr-1")).toBeNull();
      expect(JSON.parse(kv.getStringSync("goat2:thread-baseline-index") ?? "[]")).toEqual([]);
    } finally {
      store.remove();
    }
  });

  it("rebuilds an older file without auto-vacuum only when asked", async () => {
    const store = await fileDb({ withoutAutoVacuum: true });
    try {
      const { db, kv } = store;
      expect(db.prepare("PRAGMA auto_vacuum").get()).toMatchObject({ auto_vacuum: 0 });
      for (let i = 0; i < 64; i++) kv.setStringSync("k:" + i, "z".repeat(32 * 1024));
      for (let i = 0; i < 64; i++) kv.deleteKeySync("k:" + i);
      kv.trimSync!();
      expect(db.prepare("PRAGMA auto_vacuum").get()).toMatchObject({ auto_vacuum: 0 });
      kv.trimSync!({ convertAutoVacuum: true });
      expect(db.prepare("PRAGMA auto_vacuum").get()).toMatchObject({ auto_vacuum: 2 });
      expect(db.prepare("PRAGMA freelist_count").get()).toMatchObject({ freelist_count: 0 });
    } finally {
      store.remove();
    }
  });
});
