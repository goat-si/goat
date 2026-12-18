import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { vi } from "vite-plus/test";

const openDatabaseAsync = vi.hoisted(() => vi.fn());

vi.mock("./mobile-database-migration", () => ({ openMigratedMobileDatabase: openDatabaseAsync }));

vi.mock("expo-sqlite", () => ({ openDatabaseAsync }));

// Legacy cache folders present on the fake disk (none unless a test adds one).
const legacyFolders = vi.hoisted(() => new Set<string>());

vi.mock("expo-file-system", () => ({
  Paths: { document: "file:///documents" },
  Directory: class {
    constructor(
      _parent: unknown,
      readonly name: string,
    ) {}
    get exists() {
      return legacyFolders.has(this.name);
    }
    list() {
      return [];
    }
    delete() {
      legacyFolders.delete(this.name);
    }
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

        // The pruner's mechanics at an explicit budget (the mobile defaults have their own test).
        const countResult = yield* database.pruneLruCache!({
          maxThreads: 500,
          maxBytes: 200 * 1024 * 1024,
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


describe("bounded WAL, zero-copy sizing and storage trim", () => {
  const environmentId = "bounded-environment" as import("@goat2/contracts").EnvironmentId;
  const staleEnvironment = "removed-machine" as import("@goat2/contracts").EnvironmentId;

  async function trackedDatabase(
    options: { readonly file?: boolean; readonly fresh?: boolean; readonly separateTransactions?: boolean } = {},
  ) {
    const { DatabaseSync } = await import("node:sqlite");
    const { mkdtempSync, rmSync, statSync, existsSync } = await import("node:fs");
    const { tmpdir } = await import("node:os");
    const { join } = await import("node:path");
    const folder = options.file === true ? mkdtempSync(join(tmpdir(), "goat-mobile-wal-")) : undefined;
    const file = folder === undefined ? ":memory:" : join(folder, "cache.db");
    const sqlite = new DatabaseSync(file);
    // A fresh file has no header yet; any write (even user_version) fixes its auto-vacuum mode.
    if (options.fresh !== true) sqlite.exec("PRAGMA user_version = 1");
    const statements: string[] = [];
    const transactionStatements: string[][] = [];
    const connection = (log: string[]) => ({
      execAsync: async (sql: string) => {
        log.push(sql);
        sqlite.exec(sql);
      },
      runAsync: async (sql: string, ...args: Array<string | number>) => {
        log.push(sql);
        return sqlite.prepare(sql).run(...args);
      },
      getFirstAsync: async (sql: string, ...args: Array<string | number>) => {
        log.push(sql);
        return sqlite.prepare(sql).get(...args);
      },
      getAllAsync: async (sql: string, ...args: Array<string | number>) => {
        log.push(sql);
        return sqlite.prepare(sql).all(...args);
      },
    });
    const database = {
      ...connection(statements),
      withExclusiveTransactionAsync: async (run: (transaction: unknown) => Promise<void>) => {
        // expo-sqlite runs each exclusive transaction on a new connection.
        const log: string[] = [];
        transactionStatements.push(log);
        await run(options.separateTransactions === true ? connection(log) : database);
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
      transactionStatements,
      walBytes: () => (folder === undefined ? 0 : size(file + "-wal")),
      remove: () => {
        if (sqlite.isOpen) sqlite.close();
        if (folder !== undefined) rmSync(folder, { recursive: true, force: true });
      },
    };
  }

  it("keeps the mobile cache budget at 48 MiB and 100 threads", () => {
    expect(MobileDatabase.SQLITE_LRU_MAX_BYTES).toBe(48 * 1024 * 1024);
    expect(MobileDatabase.SQLITE_LRU_MAX_THREADS).toBe(100);
    expect(MobileDatabase.CLIENT_DATABASE_JOURNAL_SIZE_LIMIT_BYTES).toBe(4 * 1024 * 1024);
  });

  it.effect("bounds the WAL, the page cache and free pages on the connection it opens", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(() => trackedDatabase({ file: true, fresh: true }));
      yield* Effect.scoped(
        Effect.gen(function* () {
          yield* MobileDatabase.make;
          expect(files.sqlite.prepare("PRAGMA journal_size_limit").get()).toMatchObject({
            journal_size_limit: 4 * 1024 * 1024,
          });
          expect(files.sqlite.prepare("PRAGMA cache_size").get()).toMatchObject({ cache_size: -2000 });
          // A new file takes incremental auto-vacuum before its first table.
          expect(files.sqlite.prepare("PRAGMA auto_vacuum").get()).toMatchObject({ auto_vacuum: 2 });
        }),
      );
      files.remove();
    }),
  );

  it.effect("sets the WAL limit on every exclusive transaction connection", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(() => trackedDatabase({ separateTransactions: true }));
      yield* Effect.scoped(
        Effect.gen(function* () {
          const database = yield* MobileDatabase.make;
          files.transactionStatements.length = 0;
          yield* database.saveShellRows!({
            environmentId,
            replaceAll: true,
            upserts: [{ rowKey: "head", payload: "{}" }],
            deletes: [],
          });
          files.sqlite
            .prepare(
              "INSERT INTO client_cache (environment_id, kind, cache_key, schema_version, payload, updated_at) VALUES (?, 'thread', ?, 6, ?, ?)",
            )
            .run(environmentId, "thread-1", "x", 1);
          yield* database.pruneLruCache!({ maxThreads: 0, maxBytes: 0 });
          expect(files.transactionStatements.length).toBe(2);
          for (const log of files.transactionStatements) {
            expect(log[0]).toMatch(/PRAGMA journal_size_limit = 4194304/);
          }
        }),
      );
      files.remove();
    }),
  );

  it.effect("sizes payloads with octet_length instead of copying them as blobs", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(() => trackedDatabase());
      yield* Effect.scoped(
        Effect.gen(function* () {
          const database = yield* MobileDatabase.make;
          yield* database.saveCache(environmentId, "thread", "korean", 6, "가".repeat(100));
          yield* database.saveCache(environmentId, "pull-request", "v1:list", 1, "{}");
          files.statements.length = 0;
          const pruned = yield* database.pruneLruCache!({ maxThreads: 10, maxBytes: 1_000_000 });
          const summary = yield* database.inspectCaches;
          const sql = files.statements.join("\n");
          expect(sql).not.toMatch(/CAST\(payload AS BLOB\)/i);
          expect(sql).toMatch(/octet_length\(payload\)/);
          // UTF-8 bytes, not characters.
          expect(pruned.remainingBytes).toBe(302);
          expect(summary.find((row) => row.kind === "thread")?.payloadBytes).toBe(300);
        }),
      );
      files.remove();
    }),
  );

  it.effect("drops the per-row shell cache of an environment that stopped writing", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(() => trackedDatabase());
      yield* Effect.scoped(
        Effect.gen(function* () {
          const database = yield* MobileDatabase.make;
          const insert = files.sqlite.prepare(
            "INSERT INTO shell_cache_rows (environment_id, row_key, payload, updated_at) VALUES (?, ?, ?, ?)",
          );
          // 31 days without a write (the limit is 30).
          const old = Date.now() - 31 * 24 * 60 * 60_000;
          for (let index = 0; index < 300; index += 1) insert.run(staleEnvironment, "t:" + index, "{}", old);
          insert.run(environmentId, "head", "{}", old);
          insert.run(environmentId, "t:1", "{}", Date.now());
          // An environment with a queued note keeps everything.
          insert.run("outbox-machine", "head", "{}", old);
          yield* database.saveNoteOutbox("outbox-machine", "draft.md", "pending", 1);

          const result = yield* database.pruneLruCache!();
          expect(yield* database.loadShellRows!(staleEnvironment)).toEqual([]);
          expect((yield* database.loadShellRows!(environmentId)).length).toBe(2);
          expect((yield* database.loadShellRows!("outbox-machine" as never)).length).toBe(1);
          expect(result.evictedShellEnvironments).toBe(1);
        }),
      );
      files.remove();
    }),
  );

  it.effect("writes nothing when a record is saved again unchanged", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(() => trackedDatabase());
      yield* Effect.scoped(
        Effect.gen(function* () {
          const database = yield* MobileDatabase.make;
          const updatedAt = () =>
            (files.sqlite
              .prepare("SELECT updated_at AS updatedAt FROM client_cache WHERE kind = 'server-config'")
              .get() as { updatedAt: number }).updatedAt;
          const config = JSON.stringify({ providers: "x".repeat(10_000) });
          yield* database.saveCache(environmentId, "server-config", "config", 1, config);
          files.sqlite.exec("UPDATE client_cache SET updated_at = 5 WHERE kind = 'server-config'");
          yield* database.saveCache(environmentId, "server-config", "config", 1, config);
          expect(updatedAt()).toBe(5);
          yield* database.saveCache(environmentId, "server-config", "config", 1, config + " ");
          expect(updatedAt()).toBeGreaterThan(5);
        }),
      );
      files.remove();
    }),
  );

  it.effect("truncates the WAL, returns free pages and releases memory on trim", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(() => trackedDatabase({ file: true, fresh: true }));
      yield* Effect.scoped(
        Effect.gen(function* () {
          const database = yield* MobileDatabase.make;
          const payload = "x".repeat(8192);
          for (let index = 0; index < 300; index += 1) {
            yield* database.saveCache(environmentId, "thread", "thread-" + index, 6, payload);
          }
          yield* database.pruneLruCache!({ maxThreads: 10 });
          const freeBefore = (files.sqlite.prepare("PRAGMA freelist_count").get() as { freelist_count: number }).freelist_count;
          expect(freeBefore).toBeGreaterThan(0);
          expect(files.walBytes()).toBeGreaterThan(0);
          files.statements.length = 0;
          const result = yield* database.trimStorage!();
          expect(result.checkpointBusy).toBe(false);
          expect(result.vacuumedPages).toBe(Math.min(freeBefore, MobileDatabase.INCREMENTAL_VACUUM_MAX_PAGES));
          expect(files.walBytes()).toBe(0);
          expect(files.statements.join("\n")).toMatch(/PRAGMA shrink_memory/);
          expect(
            (files.sqlite.prepare("PRAGMA freelist_count").get() as { freelist_count: number }).freelist_count,
          ).toBe(Math.max(0, freeBefore - MobileDatabase.INCREMENTAL_VACUUM_MAX_PAGES));
        }),
      );
      files.remove();
    }),
  );

  it.effect("converts an older file to incremental auto-vacuum once it is mostly free pages", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(() => trackedDatabase({ file: true }));
      // An older app version created the file without auto-vacuum.
      files.sqlite.exec(
        "PRAGMA auto_vacuum = NONE; CREATE TABLE client_cache (environment_id TEXT NOT NULL, kind TEXT NOT NULL, cache_key TEXT NOT NULL, schema_version INTEGER NOT NULL, payload TEXT NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY (environment_id, kind, cache_key)) WITHOUT ROWID;",
      );
      yield* Effect.scoped(
        Effect.gen(function* () {
          const database = yield* MobileDatabase.make;
          expect(files.sqlite.prepare("PRAGMA auto_vacuum").get()).toMatchObject({ auto_vacuum: 0 });
          const payload = "x".repeat(64 * 1024);
          for (let index = 0; index < 320; index += 1) {
            yield* database.saveCache(environmentId, "thread", "thread-" + index, 6, payload);
          }
          yield* database.clearAllCaches;
          // On the way to the background nothing is rebuilt.
          const quick = yield* database.trimStorage!();
          expect(quick.convertedAutoVacuum).toBe(false);
          const converted = yield* database.trimStorage!({ convertAutoVacuum: true });
          expect(converted.convertedAutoVacuum).toBe(true);
          expect(files.sqlite.prepare("PRAGMA auto_vacuum").get()).toMatchObject({ auto_vacuum: 2 });
          expect(files.sqlite.prepare("PRAGMA freelist_count").get()).toMatchObject({ freelist_count: 0 });
          expect(files.walBytes()).toBe(0);
        }),
      );
      files.remove();
    }),
  );

  it.effect("removes the legacy cache folders once an earlier launch finished migrating them", () =>
    Effect.gen(function* () {
      const files = yield* Effect.promise(() => trackedDatabase({ file: true }));
      legacyFolders.add("connection-thread-snapshots");
      legacyFolders.add("shell-snapshots");
      // This launch moves the schema to version 2; the folders stay for now.
      yield* Effect.scoped(MobileDatabase.make);
      expect([...legacyFolders].sort()).toEqual(["connection-thread-snapshots", "shell-snapshots"]);
      files.sqlite.open();
      openDatabaseAsync.mockResolvedValueOnce({
        execAsync: async (sql: string) => void files.sqlite.exec(sql),
        runAsync: async (sql: string, ...args: Array<string | number>) => files.sqlite.prepare(sql).run(...args),
        getFirstAsync: async (sql: string, ...args: Array<string | number>) => files.sqlite.prepare(sql).get(...args),
        getAllAsync: async (sql: string, ...args: Array<string | number>) => files.sqlite.prepare(sql).all(...args),
        withExclusiveTransactionAsync: async () => {},
        closeAsync: async () => files.sqlite.close(),
      });
      yield* Effect.scoped(MobileDatabase.make);
      expect([...legacyFolders]).toEqual([]);
      files.remove();
    }),
  );
});

describe("prune decisions rechecked inside the transaction", () => {
  const environmentId = "recheck-environment" as import("@goat2/contracts").EnvironmentId;

  async function interceptedDatabase(afterRead: (sql: string, sqlite: import("node:sqlite").DatabaseSync) => void) {
    const { DatabaseSync } = await import("node:sqlite");
    const sqlite = new DatabaseSync(":memory:");
    sqlite.exec("PRAGMA user_version = 1");
    const database = {
      execAsync: async (sql: string) => void sqlite.exec(sql),
      runAsync: async (sql: string, ...args: Array<string | number>) => sqlite.prepare(sql).run(...args),
      getFirstAsync: async (sql: string, ...args: Array<string | number>) => sqlite.prepare(sql).get(...args),
      getAllAsync: async (sql: string, ...args: Array<string | number>) => {
        const rows = sqlite.prepare(sql).all(...args);
        afterRead(sql, sqlite);
        return rows;
      },
      withExclusiveTransactionAsync: async (run: (transaction: unknown) => Promise<void>) => {
        await run(database);
      },
      closeAsync: async () => sqlite.close(),
    };
    openDatabaseAsync.mockResolvedValueOnce(database);
    return sqlite;
  }

  it.effect("keeps a row rewritten after the LRU read", () =>
    Effect.scoped(
      Effect.gen(function* () {
        let rewrite = false;
        const sqlite = yield* Effect.promise(() =>
          interceptedDatabase((sql, db) => {
            if (rewrite && /FROM client_cache/.test(sql)) {
              rewrite = false;
              db.prepare("UPDATE client_cache SET updated_at = ? WHERE cache_key = 'thread-1'").run(Date.now() + 60_000);
            }
          }),
        );
        const database = yield* MobileDatabase.make;
        sqlite
          .prepare("INSERT INTO client_cache (environment_id, kind, cache_key, schema_version, payload, updated_at) VALUES (?, 'thread', 'thread-1', 6, 'x', 1)")
          .run(environmentId);
        rewrite = true;
        const result = yield* database.pruneLruCache!({ maxThreads: 0 });
        expect(Option.isSome(yield* database.loadCache(environmentId, "thread", "thread-1"))).toBe(true);
        // Only what the transaction removed is reported.
        expect(result.evictedThreads).toBe(0);
        expect(result.remainingThreads).toBe(1);
      }),
    ),
  );

  it.effect("keeps a stale shell whose machine queued a note after the read", () =>
    Effect.scoped(
      Effect.gen(function* () {
        let queueNote = false;
        const sqlite = yield* Effect.promise(() =>
          interceptedDatabase((sql, db) => {
            if (queueNote && /FROM shell_cache_rows/.test(sql)) {
              queueNote = false;
              db.prepare("INSERT INTO note_outbox (environment_id, path, payload, updated_at) VALUES (?, 'n.md', 'p', 1)").run(environmentId);
            }
          }),
        );
        const database = yield* MobileDatabase.make;
        sqlite
          .prepare("INSERT INTO shell_cache_rows (environment_id, row_key, payload, updated_at) VALUES (?, 'head', '{}', ?)")
          .run(environmentId, Date.now() - 31 * 24 * 60 * 60_000);
        queueNote = true;
        const result = yield* database.pruneLruCache!();
        expect((yield* database.loadShellRows!(environmentId)).length).toBe(1);
        expect(result.evictedShellEnvironments).toBe(0);
      }),
    ),
  );
});
