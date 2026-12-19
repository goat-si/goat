import { EnvironmentId, ProjectId, ThreadId, type OrchestrationV2ShellSnapshot, type OrchestrationV2ThreadShell } from "@goat2/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type { DatabaseSync } from "node:sqlite";
import { vi } from "vite-plus/test";

import { makeRawThreadShell } from "../test-fixtures";

const openDatabaseAsync = vi.hoisted(() => vi.fn());
vi.mock("../persistence/mobile-database-migration", () => ({ openMigratedMobileDatabase: openDatabaseAsync }));
vi.mock("expo-sqlite", () => ({ openDatabaseAsync }));

import * as MobileDatabase from "../persistence/mobile-database";
import { make } from "./environment-cache-store";
import { SHELL_CACHE_MAX_ROWS_PER_ENVIRONMENT } from "./shell-cache-rows";

// PERF-P1-06 fixture: 25 machines x 6 threads = 150 thread rows in one home-host shell (includeRemote).
const MACHINES = 25;
const THREADS_PER_MACHINE = 6;
const CHANGED_ROWS_PER_UPDATE = 3;
const UPDATES = 20;
const ENVIRONMENT_ID = EnvironmentId.make("home-host");
const OTHER_ENVIRONMENT_ID = EnvironmentId.make("other-host");
const BASE = DateTime.makeUnsafe("2026-12-04T00:00:00.000Z");
const NO_PRUNE = { pruneEveryWrites: 1_000_000, pruneIntervalMs: 1_000_000_000 };

function fleetThread(machine: number, index: number, tick: number): OrchestrationV2ThreadShell {
  const id = ThreadId.make(`m${machine}-thread-${index}`);
  const at = DateTime.add(BASE, { seconds: tick });
  return makeRawThreadShell({
    id,
    projectId: ProjectId.make(`m${machine}-project-${index % 2}`),
    title: `Machine ${machine} task ${index}: refactor the sync layer and fix flaky tests`,
    branch: `goat/m${machine}-task-${index}`,
    worktreePath: `/home/dev/.goat2/worktrees/repo/m${machine}-task-${index}`,
    status: tick % 2 === 0 ? "running" : "idle",
    latestVisibleMessage: {
      id: `msg-${machine}-${index}-${tick}` as never,
      role: "assistant",
      text: `Tick ${tick}: `.concat("I updated the reducer, reran the suite and pushed the branch. ".repeat(6)),
      updatedAt: at,
    },
    latestUserMessageAt: at,
    itemCount: 40 + tick,
    visibleItemCount: 20 + tick,
    updatedAt: at,
  });
}

function fleetSnapshot(): OrchestrationV2ShellSnapshot {
  const threads: Array<OrchestrationV2ThreadShell> = [];
  for (let machine = 0; machine < MACHINES; machine += 1)
    for (let index = 0; index < THREADS_PER_MACHINE; index += 1) threads.push(fleetThread(machine, index, 0));
  const projects = Array.from({ length: MACHINES * 2 }, (_, n) => ({
    id: ProjectId.make(`m${Math.floor(n / 2)}-project-${n % 2}`),
    title: `Project ${n}`,
    workspaceRoot: `/home/dev/repo-${n}`,
    repositoryIdentity: null,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-12-01T00:00:00.000Z",
    updatedAt: "2026-12-01T00:00:00.000Z",
  }));
  return { schemaVersion: 1, snapshotSequence: 1, projects, threads, archivedThreads: [] } as OrchestrationV2ShellSnapshot;
}

/** One in-memory SQLite file shared by every "process" (MobileDatabase.make) of a test. */
function sharedSqlite(sqlite: DatabaseSync) {
  const written = { bytes: 0, statements: 0, failWrites: false };
  const database = {
    execAsync: async (sql: string) => {
      sqlite.exec(sql);
    },
    runAsync: async (sql: string, ...args: Array<string | number>) => {
      if (written.failWrites && /^\s*INSERT INTO shell_cache_rows/.test(sql)) throw new Error("disk full");
      written.statements += 1;
      for (const arg of args) if (typeof arg === "string") written.bytes += Buffer.byteLength(arg);
      return sqlite.prepare(sql).run(...args);
    },
    getFirstAsync: async (sql: string, ...args: Array<string | number>) => sqlite.prepare(sql).get(...args),
    getAllAsync: async (sql: string, ...args: Array<string | number>) => sqlite.prepare(sql).all(...args),
    withExclusiveTransactionAsync: async (run: (transaction: unknown) => Promise<void>) => {
      sqlite.exec("BEGIN");
      try {
        await run(database);
        sqlite.exec("COMMIT");
      } catch (error) {
        sqlite.exec("ROLLBACK");
        throw error;
      }
    },
    closeAsync: async () => {},
  };
  return {
    written,
    /** A new process: opens the same database and builds a fresh cache store on it. */
    openStore: Effect.gen(function* () {
      openDatabaseAsync.mockResolvedValueOnce(database);
      const mobileDatabase = yield* MobileDatabase.make;
      const store = yield* make(NO_PRUNE).pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, mobileDatabase),
      );
      return { store, database: mobileDatabase };
    }),
    rowKeys: (environmentId: string) =>
      (sqlite
        .prepare("SELECT row_key AS rowKey FROM shell_cache_rows WHERE environment_id = ? ORDER BY row_key")
        .all(environmentId) as Array<{ rowKey: string }>).map((row) => row.rowKey),
  };
}

const newSqlite = Effect.promise(async () => {
  const { DatabaseSync } = await import("node:sqlite");
  const sqlite = new DatabaseSync(":memory:");
  sqlite.exec("PRAGMA user_version = 2");
  return sqlite;
});

function changeRows(snapshot: OrchestrationV2ShellSnapshot, tick: number): OrchestrationV2ShellSnapshot {
  const threads = [...snapshot.threads];
  for (let n = 0; n < CHANGED_ROWS_PER_UPDATE; n += 1) {
    const slot = (tick * 7 + n * 31) % threads.length;
    threads[slot] = fleetThread(Math.floor(slot / THREADS_PER_MACHINE), slot % THREADS_PER_MACHINE, tick);
  }
  return { ...snapshot, snapshotSequence: snapshot.snapshotSequence + 1, threads };
}

const median = (values: ReadonlyArray<number>) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)]!;

function expectSameShell(actual: OrchestrationV2ShellSnapshot, expected: OrchestrationV2ShellSnapshot) {
  expect(actual.snapshotSequence).toBe(expected.snapshotSequence);
  expect(actual.projects.map((project) => project.id)).toEqual(expected.projects.map((project) => project.id));
  for (const list of ["threads", "archivedThreads"] as const) {
    expect(actual[list].map((thread) => [thread.id, thread.status, thread.latestVisibleMessage?.text])).toEqual(
      expected[list].map((thread) => [thread.id, thread.status, thread.latestVisibleMessage?.text]),
    );
  }
}

describe("PERF-P1-06 per-row shell cache with 25 machines / 150 threads", () => {
  it.effect("writes only the changed rows on a live update", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const shared = sharedSqlite(yield* newSqlite);
        const { store } = yield* shared.openStore;
        let snapshot = fleetSnapshot();
        yield* store.saveShell(ENVIRONMENT_ID, snapshot);
        const firstBytes = shared.written.bytes;

        const bytesPerUpdate: Array<number> = [];
        const msPerUpdate: Array<number> = [];
        for (let tick = 1; tick <= UPDATES; tick += 1) {
          snapshot = changeRows(snapshot, tick);
          const before = shared.written.bytes;
          const started = performance.now();
          yield* store.saveShell(ENVIRONMENT_ID, snapshot);
          msPerUpdate.push(performance.now() - started);
          bytesPerUpdate.push(shared.written.bytes - before);
        }
        const sorted = [...msPerUpdate].sort((a, b) => a - b);
        console.log(
          "PERF-P1-06 shell cache",
          JSON.stringify({
            threads: snapshot.threads.length,
            firstSaveBytes: firstBytes,
            medianBytesPerUpdate: median(bytesPerUpdate),
            medianMsPerUpdate: Number(median(msPerUpdate).toFixed(2)),
            p90MsPerUpdate: Number(sorted[Math.floor(sorted.length * 0.9)]!.toFixed(2)),
          }),
        );

        expectSameShell(Option.getOrThrow(yield* store.loadShell(ENVIRONMENT_ID)), snapshot);
        // 3 changed rows of ~1.3 KiB each: a live update must not rewrite the other 147.
        expect(median(bytesPerUpdate)).toBeLessThan(firstBytes / 10);
      }),
    ),
  );

  it.effect("reloads in a new process and keeps writing only changed rows", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const shared = sharedSqlite(yield* newSqlite);
        const origin = {
          instanceId: "running-environment",
          serverVersion: "1.0.0",
          databaseMigration: 89,
          omitIdleSubagents: false,
          omitOlderSettled: false,
          snapshotAt: 0,
        };
        const first = yield* shared.openStore;
        const snapshot = fleetSnapshot();
        yield* first.store.saveShell(ENVIRONMENT_ID, snapshot, origin);

        const second = yield* shared.openStore;
        const loaded = Option.getOrThrow(yield* second.store.loadShell(ENVIRONMENT_ID));
        expect(loaded.origin).toEqual(origin);
        expectSameShell(loaded, snapshot);

        // The restarted process saves what the server sends (new objects for every row) with 3 changes.
        const fromServer = changeRows(
          { ...snapshot, threads: snapshot.threads.map((thread) => ({ ...thread })) },
          1,
        );
        const before = shared.written.bytes;
        yield* second.store.saveShell(ENVIRONMENT_ID, fromServer, origin);
        expect(shared.written.bytes - before).toBeLessThan(10_000);
        expectSameShell(Option.getOrThrow(yield* second.store.loadShell(ENVIRONMENT_ID)), fromServer);
      }),
    ),
  );

  it.effect("removes, reorders and archives rows", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const shared = sharedSqlite(yield* newSqlite);
        const { store } = yield* shared.openStore;
        const snapshot = fleetSnapshot();
        yield* store.saveShell(ENVIRONMENT_ID, snapshot);
        const [archived, removed, ...rest] = snapshot.threads;
        const next: OrchestrationV2ShellSnapshot = {
          ...snapshot,
          snapshotSequence: 2,
          threads: [...rest].reverse(),
          archivedThreads: [archived!],
        };
        yield* store.saveShell(ENVIRONMENT_ID, next);
        expect(shared.rowKeys(ENVIRONMENT_ID)).not.toContain(`t:${removed!.id}`);
        expect(shared.rowKeys(ENVIRONMENT_ID)).not.toContain(`t:${archived!.id}`);
        expect(shared.rowKeys(ENVIRONMENT_ID)).toContain(`a:${archived!.id}`);
        expectSameShell(Option.getOrThrow(yield* (yield* shared.openStore).store.loadShell(ENVIRONMENT_ID)), next);
      }),
    ),
  );

  it.effect("loads an old single-row snapshot and replaces it on the next save", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const shared = sharedSqlite(yield* newSqlite);
        const old = yield* shared.openStore;
        const snapshot = fleetSnapshot();
        // A cache written before PERF-P1-06: the store without per-row support writes one row.
        const legacy = yield* make(NO_PRUNE).pipe(
          Effect.provideService(MobileDatabase.MobileDatabase, {
            ...old.database,
            saveShellRows: undefined,
            loadShellRows: undefined,
          }),
        );
        yield* legacy.saveShell(ENVIRONMENT_ID, snapshot);
        expect(Option.isSome(yield* old.database.loadCache(ENVIRONMENT_ID, "shell", "snapshot"))).toBe(true);

        const upgraded = yield* shared.openStore;
        expectSameShell(Option.getOrThrow(yield* upgraded.store.loadShell(ENVIRONMENT_ID)), snapshot);
        const next = changeRows(snapshot, 1);
        yield* upgraded.store.saveShell(ENVIRONMENT_ID, next);
        expect(Option.isNone(yield* upgraded.database.loadCache(ENVIRONMENT_ID, "shell", "snapshot"))).toBe(true);
        expectSameShell(Option.getOrThrow(yield* upgraded.store.loadShell(ENVIRONMENT_ID)), next);
      }),
    ),
  );

  it.effect("treats a partial or corrupt row set as a miss and drops it", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const sqlite = yield* newSqlite;
        const shared = sharedSqlite(sqlite);
        const { store } = yield* shared.openStore;
        const snapshot = fleetSnapshot();
        yield* store.saveShell(ENVIRONMENT_ID, snapshot);
        yield* store.saveShell(OTHER_ENVIRONMENT_ID, snapshot);
        sqlite
          .prepare("DELETE FROM shell_cache_rows WHERE environment_id = ? AND row_key = ?")
          .run(ENVIRONMENT_ID, `t:${snapshot.threads[5]!.id}`);
        sqlite
          .prepare("UPDATE shell_cache_rows SET payload = '{not-json' WHERE environment_id = ? AND row_key = 'projects'")
          .run(OTHER_ENVIRONMENT_ID);

        const fresh = (yield* shared.openStore).store;
        expect(yield* fresh.loadShell(ENVIRONMENT_ID)).toEqual(Option.none());
        expect(yield* fresh.loadShell(OTHER_ENVIRONMENT_ID)).toEqual(Option.none());
        expect(shared.rowKeys(ENVIRONMENT_ID)).toEqual([]);
        expect(shared.rowKeys(OTHER_ENVIRONMENT_ID)).toEqual([]);
        yield* fresh.saveShell(ENVIRONMENT_ID, snapshot);
        expectSameShell(Option.getOrThrow(yield* fresh.loadShell(ENVIRONMENT_ID)), snapshot);
      }),
    ),
  );

  it.effect("rewrites every row after a failed write so the cache never keeps a stale row", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const shared = sharedSqlite(yield* newSqlite);
        const { store } = yield* shared.openStore;
        const snapshot = fleetSnapshot();
        yield* store.saveShell(ENVIRONMENT_ID, snapshot);
        const failed = changeRows(snapshot, 1);
        shared.written.failWrites = true;
        expect((yield* Effect.result(store.saveShell(ENVIRONMENT_ID, failed)))._tag).toBe("Failure");
        shared.written.failWrites = false;
        // The failed transaction rolled back, so disk still has `snapshot`; the next save must write
        // the rows `failed` changed even though this one changes nothing new.
        yield* store.saveShell(ENVIRONMENT_ID, failed);
        expectSameShell(Option.getOrThrow(yield* (yield* shared.openStore).store.loadShell(ENVIRONMENT_ID)), failed);
      }),
    ),
  );

  it.effect("clears the rows with the environment, the shell kind and all caches", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const shared = sharedSqlite(yield* newSqlite);
        const { store, database } = yield* shared.openStore;
        const snapshot = fleetSnapshot();
        yield* store.saveShell(ENVIRONMENT_ID, snapshot);
        yield* store.saveShell(OTHER_ENVIRONMENT_ID, snapshot);
        const summary = yield* database.inspectCaches;
        expect(summary.find((row) => row.environmentId === ENVIRONMENT_ID && row.kind === "shell")).toMatchObject({
          recordCount: 1,
        });

        yield* store.clear(ENVIRONMENT_ID);
        expect(shared.rowKeys(ENVIRONMENT_ID)).toEqual([]);
        expect(yield* store.loadShell(ENVIRONMENT_ID)).toEqual(Option.none());
        // After a clear the next save is a full write again, and loads back whole.
        yield* store.saveShell(ENVIRONMENT_ID, snapshot);
        expectSameShell(Option.getOrThrow(yield* store.loadShell(ENVIRONMENT_ID)), snapshot);

        yield* database.clearCacheKind(OTHER_ENVIRONMENT_ID, "shell");
        expect(shared.rowKeys(OTHER_ENVIRONMENT_ID)).toEqual([]);
        yield* database.clearAllCaches;
        expect(shared.rowKeys(ENVIRONMENT_ID)).toEqual([]);
      }),
    ),
  );
  it.effect("rewrites every row when a database-level clear wiped them behind the store's back", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const shared = sharedSqlite(yield* newSqlite);
        const { store, database } = yield* shared.openStore;
        let snapshot = fleetSnapshot();
        yield* store.saveShell(ENVIRONMENT_ID, snapshot);
        yield* store.saveShell(OTHER_ENVIRONMENT_ID, snapshot);

        // Settings clears through MobileDatabase directly (client-cache-state.ts), not through the store.
        yield* database.clearAllCaches;
        snapshot = changeRows(snapshot, 1);
        yield* store.saveShell(ENVIRONMENT_ID, snapshot);
        expectSameShell(Option.getOrThrow(yield* (yield* shared.openStore).store.loadShell(ENVIRONMENT_ID)), snapshot);

        yield* database.clearEnvironmentCache(OTHER_ENVIRONMENT_ID);
        const other = changeRows(fleetSnapshot(), 2);
        yield* store.saveShell(OTHER_ENVIRONMENT_ID, other);
        expectSameShell(Option.getOrThrow(yield* (yield* shared.openStore).store.loadShell(OTHER_ENVIRONMENT_ID)), other);

        // Back to incremental writes once the rows are whole again.
        const before = shared.written.bytes;
        yield* store.saveShell(ENVIRONMENT_ID, changeRows(snapshot, 3));
        expect(shared.written.bytes - before).toBeLessThan(10_000);
      }),
    ),
  );
});

describe("shell cache encoding after a launch and the per-environment row cap", () => {
  it.effect("encodes only the changed rows on the first save after a launch", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const shared = sharedSqlite(yield* newSqlite);
        const first = yield* shared.openStore;
        const snapshot = fleetSnapshot();
        yield* first.store.saveShell(ENVIRONMENT_ID, snapshot);

        // A new process loads the cached shell; the live shell keeps those row objects.
        const second = yield* shared.openStore;
        const loaded = Option.getOrThrow(yield* second.store.loadShell(ENVIRONMENT_ID));
        const next = changeRows(loaded, 1);
        const stringify = vi.spyOn(JSON, "stringify");
        try {
          yield* second.store.saveShell(ENVIRONMENT_ID, next);
          // Head, order and the 3 changed rows; never the other 147 rows.
          expect(stringify.mock.calls.length).toBeLessThanOrEqual(CHANGED_ROWS_PER_UPDATE + 4);
        } finally {
          stringify.mockRestore();
        }
        expectSameShell(Option.getOrThrow(yield* (yield* shared.openStore).store.loadShell(ENVIRONMENT_ID)), next);
      }),
    ),
  );

  it.effect("stores an oversized shell not at all, and once it fits again stores it whole", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const shared = sharedSqlite(yield* newSqlite);
        const { store } = yield* shared.openStore;
        const small = fleetSnapshot();
        yield* store.saveShell(ENVIRONMENT_ID, small);
        expect(shared.rowKeys(ENVIRONMENT_ID).length).toBe(small.threads.length + 3);

        const base = small.threads[0]!;
        const huge: OrchestrationV2ShellSnapshot = {
          ...small,
          snapshotSequence: 2,
          threads: Array.from({ length: SHELL_CACHE_MAX_ROWS_PER_ENVIRONMENT }, (_, n) => ({
            ...base,
            id: ThreadId.make("many-" + n),
          })),
        };
        yield* store.saveShell(ENVIRONMENT_ID, huge);
        expect(shared.rowKeys(ENVIRONMENT_ID)).toEqual([]);
        expect(yield* store.loadShell(ENVIRONMENT_ID)).toEqual(Option.none());

        // Still oversized: nothing is encoded or written again.
        const statements = shared.written.statements;
        const stringify = vi.spyOn(JSON, "stringify");
        try {
          yield* store.saveShell(ENVIRONMENT_ID, { ...huge, snapshotSequence: 3 });
          expect(stringify).not.toHaveBeenCalled();
        } finally {
          stringify.mockRestore();
        }
        expect(shared.written.statements).toBe(statements);

        const fits = { ...small, snapshotSequence: 4 };
        yield* store.saveShell(ENVIRONMENT_ID, fits);
        expectSameShell(Option.getOrThrow(yield* store.loadShell(ENVIRONMENT_ID)), fits);
      }),
    ),
  );
});
