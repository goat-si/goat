import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { vi } from "vite-plus/test";

const openDatabaseAsync = vi.hoisted(() => vi.fn());

vi.mock("./mobile-database-migration", () => ({ openMigratedMobileDatabase: openDatabaseAsync }));

vi.mock("expo-sqlite", () => ({ openDatabaseAsync }));

vi.mock("expo-file-system", () => ({
  Paths: { document: "file:///documents" },
  Directory: class {
    readonly exists = false;
  },
  File: class {},
}));

import * as MobileDatabase from "./mobile-database";

describe("mobile database legacy cache migration", () => {
  it("maps legacy thread records to their SQLite identity", () => {
    const payload = JSON.stringify({
      schemaVersion: 2,
      environmentId: "environment-1",
      threadId: "thread-1",
      snapshot: {},
    });

    expect(MobileDatabase.decodeLegacyCacheRecord("connection-thread-snapshots", payload)).toEqual({
      environmentId: "environment-1",
      kind: "thread",
      cacheKey: "thread-1",
      schemaVersion: 2,
      payload,
    });
  });

  it("skips malformed legacy records", () => {
    expect(MobileDatabase.decodeLegacyCacheRecord("connection-vcs-refs", "{not-json")).toBeNull();
    expect(
      MobileDatabase.decodeLegacyCacheRecord(
        "connection-vcs-refs",
        JSON.stringify({ schemaVersion: 1, environmentId: "environment-1" }),
      ),
    ).toBeNull();
  });
});

describe("offline pull request cache", () => {
  const environmentId = "cached-environment" as import("@goat2/contracts").EnvironmentId;
  const otherEnvironment = "other-environment" as import("@goat2/contracts").EnvironmentId;

  async function sqliteDatabase() {
    const { DatabaseSync } = await import("node:sqlite");
    const sqlite = new DatabaseSync(":memory:");
    sqlite.exec("PRAGMA user_version = 1");
    const database = {
      execAsync: async (sql: string) => {
        sqlite.exec(sql);
      },
      runAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).run(...args),
      getFirstAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).get(...args),
      getAllAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).all(...args),
      withExclusiveTransactionAsync: async (run: (transaction: unknown) => Promise<void>) => {
        await run(database);
      },
      closeAsync: async () => {
        sqlite.close();
      },
    };
    openDatabaseAsync.mockResolvedValueOnce(database);
    return sqlite;
  }

  it.effect("restores saved records and clears them with the environment", () =>
    Effect.scoped(
      Effect.gen(function* () {
        yield* Effect.promise(sqliteDatabase);
        const database = yield* MobileDatabase.make;
        yield* database.saveCache(environmentId, "pull-request", "v1:list", 1, '{"entries":[]}');
        yield* database.saveCache(otherEnvironment, "pull-request", "v1:list", 1, "other");
        expect(yield* database.loadCache(environmentId, "pull-request", "v1:list")).toEqual(
          Option.some('{"entries":[]}'),
        );
        yield* database.clearEnvironmentCache(environmentId);
        expect((yield* database.loadCache(environmentId, "pull-request", "v1:list"))._tag).toBe(
          "None",
        );
        expect((yield* database.loadCache(otherEnvironment, "pull-request", "v1:list"))._tag).toBe(
          "Some",
        );
      }),
    ),
  );
});

describe("durable notes outbox migration", () => {
  const environmentId = "notes-hub" as import("@goat2/contracts").EnvironmentId;
  async function versionOneDatabase() {
    const { DatabaseSync } = await import("node:sqlite");
    const sqlite = new DatabaseSync(":memory:");
    sqlite.exec(`PRAGMA user_version = 1;
      CREATE TABLE client_preferences (singleton INTEGER PRIMARY KEY, payload TEXT NOT NULL, updated_at INTEGER NOT NULL);
      INSERT INTO client_preferences VALUES (1, '{"theme":"dark"}', 123);`);
    const database = {
      execAsync: async (sql: string) => {
        sqlite.exec(sql);
      },
      runAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).run(...args),
      getFirstAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).get(...args),
      getAllAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).all(...args),
      withExclusiveTransactionAsync: async (run: (transaction: unknown) => Promise<void>) => {
        await run(database);
      },
      closeAsync: async () => {
        sqlite.close();
      },
    };
    openDatabaseAsync.mockResolvedValueOnce(database);
    return sqlite;
  }
  it.effect(
    "upgrades v1 without losing preferences and preserves drafts through every cache clear",
    () =>
      Effect.scoped(
        Effect.gen(function* () {
          const sqlite = yield* Effect.promise(versionOneDatabase);
          const database = yield* MobileDatabase.make;
          expect(sqlite.prepare("PRAGMA user_version").get()).toMatchObject({ user_version: 2 });
          expect(yield* database.loadPreferencesJson).toEqual(
            Option.some({ payload: '{"theme":"dark"}', updatedAt: 123 }),
          );
          const pending = JSON.stringify({
            body: "pending",
            baseRevision: null,
            localUpdatedAt: 100,
            state: "pending",
          });
          const conflict = JSON.stringify({
            body: "conflicted",
            baseRevision: "original",
            current: { body: "theirs" },
            localUpdatedAt: 101,
            state: "conflict",
          });
          yield* database.saveNoteOutbox(environmentId, "note.md", pending, 100);
          yield* database.saveNoteOutbox(environmentId, "project/note.md", conflict, 101);
          yield* database.saveCache(environmentId, "thread", "cached-thread", 1, "cached");
          yield* database.clearCacheKind(environmentId, "thread");
          yield* database.clearEnvironmentCache(environmentId);
          yield* database.clearAllCaches;
          expect(yield* database.loadNoteOutbox).toEqual([pending, conflict]);
          expect(yield* database.inspectCaches).toEqual([]);
        }),
      ),
  );
  it.effect(
    "coalesces only matching environment/path rows and removes only the acknowledged note",
    () =>
      Effect.scoped(
        Effect.gen(function* () {
          yield* Effect.promise(versionOneDatabase);
          const database = yield* MobileDatabase.make;
          yield* database.saveNoteOutbox(environmentId, "note.md", "first", 1);
          yield* database.saveNoteOutbox("another-hub", "note.md", "other", 2);
          yield* database.saveNoteOutbox(environmentId, "note.md", "newer", 3);
          expect(yield* database.loadNoteOutbox).toEqual(["other", "newer"]);
          yield* database.removeNoteOutbox(environmentId, "note.md");
          expect(yield* database.loadNoteOutbox).toEqual(["other"]);
        }),
      ),
  );
});

describe("indexed tail-page query and SQLite LRU cache pruner", () => {
  const environmentId = "fleet-host-1" as import("@goat2/contracts").EnvironmentId;

  async function freshSqliteDatabase() {
    const { DatabaseSync } = await import("node:sqlite");
    const sqlite = new DatabaseSync(":memory:");
    sqlite.exec("PRAGMA user_version = 2");
    const database = {
      execAsync: async (sql: string) => {
        sqlite.exec(sql);
      },
      runAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).run(...args),
      getFirstAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).get(...args),
      getAllAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).all(...args),
      withExclusiveTransactionAsync: async (run: (transaction: unknown) => Promise<void>) => {
        await run(database);
      },
      closeAsync: async () => {
        sqlite.close();
      },
    };
    openDatabaseAsync.mockResolvedValueOnce(database);
    return sqlite;
  }

  it.effect("loads newest tail page clamped to LIMIT 50 and supports cursor pagination", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const sqlite = yield* Effect.promise(freshSqliteDatabase);
        const database = yield* MobileDatabase.make;

        const insert = sqlite.prepare(
          `INSERT INTO client_cache (environment_id, kind, cache_key, schema_version, payload, updated_at)
           VALUES (?, 'thread', ?, 6, ?, ?)`,
        );
        for (let index = 1; index <= 75; index += 1) {
          insert.run(environmentId, `thread-${String(index).padStart(3, "0")}`, `{"i":${index}}`, 1_000 + index);
        }

        const firstPage = yield* database.loadTailCachePage!({
          environmentId,
          kind: "thread",
          limit: 100,
        });
        expect(firstPage).toHaveLength(MobileDatabase.SQLITE_TAIL_PAGE_LIMIT);
        expect(firstPage[0]?.cacheKey).toBe("thread-075");
        expect(firstPage[49]?.cacheKey).toBe("thread-026");

        const secondPage = yield* database.loadTailCachePage!({
          environmentId,
          kind: "thread",
          limit: 50,
          beforeUpdatedAt: firstPage[49]!.updatedAt,
        });
        expect(secondPage).toHaveLength(25);
        expect(secondPage[0]?.cacheKey).toBe("thread-025");
        expect(secondPage[24]?.cacheKey).toBe("thread-001");
      }),
    ),
  );

  it.effect("enforces <= 500 threads and byte budget while protecting pinned bots, needs_you, and outbox", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const sqlite = yield* Effect.promise(freshSqliteDatabase);
        const database = yield* MobileDatabase.make;

        const insert = sqlite.prepare(
          `INSERT INTO client_cache (environment_id, kind, cache_key, schema_version, payload, updated_at)
           VALUES (?, ?, ?, 6, ?, ?)`,
        );

        // Insert 520 threads where the 3 oldest are protected (pinned bot, needs_you, queued outbox).
        insert.run(environmentId, "thread", "pinned-bot-thread", "p".repeat(120), 1);
        insert.run(environmentId, "thread", "needs-you-thread", "n".repeat(120), 2);
        insert.run(environmentId, "thread", "queued-outbox-thread", "o".repeat(120), 3);
        for (let index = 4; index <= 520; index += 1) {
          insert.run(environmentId, "thread", `thread-${index}`, "x".repeat(120), index);
        }
        // Also insert a queued note_outbox row + its environment shell snapshot.
        yield* database.saveNoteOutbox(environmentId, "draft.md", "pending", 10);
        insert.run(environmentId, "shell", "snapshot", "s".repeat(200), 1);

        const protectedThreadKeys = new Set([
          `${environmentId}:pinned-bot-thread`,
          `${environmentId}:needs-you-thread`,
          `${environmentId}:queued-outbox-thread`,
        ]);

        const countResult = yield* database.pruneLruCache!({
          maxThreads: MobileDatabase.SQLITE_LRU_MAX_THREADS,
          maxBytes: MobileDatabase.SQLITE_LRU_MAX_BYTES,
          protectedThreadKeys,
        });
        expect(countResult.evictedThreads).toBe(20);
        expect(countResult.remainingThreads).toBe(500);

        // Protected oldest threads MUST survive.
        expect(Option.isSome(yield* database.loadCache(environmentId, "thread", "pinned-bot-thread"))).toBe(true);
        expect(Option.isSome(yield* database.loadCache(environmentId, "thread", "needs-you-thread"))).toBe(true);
        expect(Option.isSome(yield* database.loadCache(environmentId, "thread", "queued-outbox-thread"))).toBe(true);
        // Oldest unprotected thread (thread-4) MUST be evicted, newest (thread-520) kept.
        expect(Option.isNone(yield* database.loadCache(environmentId, "thread", "thread-4"))).toBe(true);
        expect(Option.isSome(yield* database.loadCache(environmentId, "thread", "thread-520"))).toBe(true);

        // Now enforce a tight byte budget and verify protected threads + outbox shell still survive.
        const byteResult = yield* database.pruneLruCache!({
          maxThreads: 500,
          maxBytes: 2_000,
          protectedThreadKeys,
        });
        expect(byteResult.remainingBytes).toBeLessThanOrEqual(2_000);
        expect(Option.isSome(yield* database.loadCache(environmentId, "thread", "pinned-bot-thread"))).toBe(true);
        expect(Option.isSome(yield* database.loadCache(environmentId, "thread", "needs-you-thread"))).toBe(true);
        expect(Option.isSome(yield* database.loadCache(environmentId, "thread", "queued-outbox-thread"))).toBe(true);
        expect(Option.isSome(yield* database.loadCache(environmentId, "shell", "snapshot"))).toBe(true);
      }),
    ),
  );
});

describe("SQLite maintenance and space reclamation", () => {
  const environmentId = "maintained-environment" as import("@goat2/contracts").EnvironmentId;

  async function fileDatabase() {
    const { DatabaseSync } = await import("node:sqlite");
    const { mkdtempSync, rmSync, statSync, existsSync } = await import("node:fs");
    const { tmpdir } = await import("node:os");
    const { join } = await import("node:path");
    const folder = mkdtempSync(join(tmpdir(), "goat-mobile-db-"));
    const file = join(folder, "cache.db");
    const sqlite = new DatabaseSync(file);
    sqlite.exec("PRAGMA user_version = 1");
    const statements: string[] = [];
    const database = {
      execAsync: async (sql: string) => {
        statements.push(sql);
        sqlite.exec(sql);
      },
      runAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).run(...args),
      getFirstAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).get(...args),
      getAllAsync: async (sql: string, ...args: Array<string | number>) =>
        sqlite.prepare(sql).all(...args),
      withExclusiveTransactionAsync: async (run: (transaction: unknown) => Promise<void>) => {
        await run(database);
      },
      closeAsync: async () => {
        sqlite.close();
      },
    };
    openDatabaseAsync.mockResolvedValueOnce(database);
    const size = (path: string) => (existsSync(path) ? statSync(path).size : 0);
    return {
      sqlite,
      statements,
      database,
      path: file,
      databaseBytes: () => size(file),
      walBytes: () => size(`${file}-wal`),
      remove: () => rmSync(folder, { recursive: true, force: true }),
    };
  }

  // Start each case from the schema actually installed by the app, then close and reopen the file.
  async function restart(
    change: string | { drop: string },
    expectedTransactions: 0 | 1,
    expectedVersion = 2,
  ) {
    const files = await fileDatabase();
    const { sqlite, database, statements } = files;
    try {
      await Effect.gen(function* () {
        const db = yield* MobileDatabase.make;
        yield* db.savePreferencesJson('{"theme":"dark"}', 123);
        yield* db.saveNoteOutbox(environmentId, "draft.md", "pending", 456);
      }).pipe(Effect.scoped, Effect.runPromise);
      sqlite.open();
      const schema = () =>
        sqlite.prepare("SELECT type, name, tbl_name FROM sqlite_master ORDER BY name").all();
      const installed = schema();
      const dropped = typeof change === "string" ? undefined : change.drop;
      sqlite.exec(typeof change === "string" ? change : `DROP ${change.drop}`);
      statements.length = 0;
      const exclusive = vi.spyOn(database, "withExclusiveTransactionAsync");
      const read = vi.spyOn(database, "getFirstAsync");
      openDatabaseAsync.mockResolvedValueOnce(database);
      await Effect.gen(function* () {
        const db = yield* MobileDatabase.make;
        expect(exclusive).toHaveBeenCalledTimes(expectedTransactions);
        expect(read).toHaveBeenCalledTimes(1);
        expect(read.mock.calls[0]?.[0]).toMatch(/pragma_user_version/i);
        expect(read.mock.calls[0]?.[0]).toMatch(/sqlite_master/i);
        expect(sqlite.prepare("PRAGMA user_version").get()).toMatchObject({
          user_version: expectedVersion,
        });
        if (dropped) expect(schema()).toEqual(installed);
        if (expectedTransactions === 0) {
          expect(statements.join(" ")).not.toMatch(/CREATE|PRAGMA user_version/i);
        }
        if (dropped !== "TABLE client_preferences") {
          expect(yield* db.loadPreferencesJson).toEqual(
            Option.some({ payload: '{"theme":"dark"}', updatedAt: 123 }),
          );
        }
        if (dropped !== "TABLE note_outbox") {
          expect(yield* db.loadNoteOutbox).toEqual(["pending"]);
        }
        expect(statements).toContain("PRAGMA optimize=0x10002;");
      }).pipe(Effect.scoped, Effect.runPromise);
      expect(statements.at(-1)).toBe("PRAGMA optimize; PRAGMA wal_checkpoint(TRUNCATE);");
    } finally {
      if (sqlite.isOpen) sqlite.close();
      files.remove();
    }
  }

  it("opens a complete v2 schema without an exclusive transaction or DDL", () =>
    restart("CREATE TABLE unrelated (id INTEGER)", 0));

  it.each([
    "TABLE client_cache",
    "TABLE shell_cache_rows",
    "TABLE note_outbox",
    "TABLE client_preferences",
    "INDEX client_cache_environment_updated",
    "INDEX client_cache_kind_env_updated",
    "INDEX client_cache_kind_lru",
  ])("repairs a v2 database missing %s", (drop) => restart({ drop }, 1));

  it.each([0, 1, 3])(
    "runs schema setup for complete version %i without downgrading",
    (version) => restart(`PRAGMA user_version = ${version}`, 1, Math.max(2, version)),
  );

  it("does not count a view in place of a table", () =>
    restart("DROP TABLE shell_cache_rows; CREATE VIEW shell_cache_rows AS SELECT 1", 1));

  it("does not count an index attached to a different table", () =>
    restart(
      "DROP INDEX client_cache_kind_lru; CREATE INDEX client_cache_kind_lru ON note_outbox(path)",
      1,
    ));

  it.effect("plans query statistics when it opens, and checkpoints the WAL when it closes", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(fileDatabase);
      yield* Effect.scoped(
        Effect.gen(function* () {
          yield* MobileDatabase.make;
          expect(files.statements.some((sql) => /PRAGMA optimize\s*=\s*0x10002/.test(sql))).toBe(true);
        }),
      );
      const closing = files.statements.at(-1) ?? "";
      expect(closing).toMatch(/PRAGMA optimize;/);
      expect(closing).toMatch(/PRAGMA wal_checkpoint\(TRUNCATE\)/);
      files.remove();
    }),
  );

  it.effect("closes the connection even when the closing maintenance fails", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(fileDatabase);
      const close = files.database.closeAsync;
      const closeAsync = vi.fn(close);
      yield* Effect.scoped(
        Effect.gen(function* () {
          yield* MobileDatabase.make;
          files.database.execAsync = async () => {
            throw new Error("disk I/O error");
          };
          files.database.closeAsync = closeAsync;
        }),
      );
      expect(closeAsync).toHaveBeenCalledTimes(1);
      files.remove();
    }),
  );

  it.effect("reports a reclaim that a reader on another connection blocked", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(fileDatabase);
      const { DatabaseSync } = yield* Effect.promise(() => import("node:sqlite"));
      yield* Effect.scoped(
        Effect.gen(function* () {
          const database = yield* MobileDatabase.make;
          yield* database.saveCache(environmentId, "thread", "thread-1", 1, "x".repeat(4096));
          const reader = new DatabaseSync(files.path);
          reader.exec("BEGIN");
          reader.prepare("SELECT COUNT(*) FROM client_cache").get();
          const result = yield* database.reclaimSpace!.pipe(Effect.result);
          reader.exec("COMMIT");
          reader.close();
          expect(result._tag).toBe("Failure");
        }),
      );
      files.remove();
    }),
  );

  it.effect("gives the space of cleared caches back to the phone", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(fileDatabase);
      yield* Effect.scoped(
        Effect.gen(function* () {
          const database = yield* MobileDatabase.make;
          const payload = "x".repeat(4096);
          for (let index = 0; index < 400; index += 1) {
            yield* database.saveCache(environmentId, "thread", `thread-${index}`, 1, payload);
          }
          yield* database.clearAllCaches;
          const before = files.databaseBytes() + files.walBytes();
          expect(database.reclaimSpace).toBeDefined();
          yield* database.reclaimSpace!;
          expect(files.walBytes()).toBe(0);
          expect(files.databaseBytes()).toBeLessThan(before / 4);
          expect((yield* database.loadCache(environmentId, "thread", "thread-1"))._tag).toBe("None");
        }),
      );
      files.remove();
    }),
  );
});

