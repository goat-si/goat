import * as NodeSqlite from "node:sqlite";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeSqliteClient from "@goat/shared/nodeSqliteClient";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import { ThreadId } from "@goat/contracts";
import { liveThreadShell } from "../mcp/McpToolAccess.testkit.ts";
import { memoryPage, selectPage, type McpThreadPageInput } from "./ProjectionMcpThreadPage.ts";
import { readOnReader } from "./readerOverloadFallback.ts";
import { assert, it } from "@effect/vitest";
import { EventId, MessageId, NodeId, ProjectId, RunId } from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Deferred from "effect/Deferred";
import * as Fiber from "effect/Fiber";
import * as SqlClient from "effect/sql/SqlClient";
import type * as ThreadManagementService from "./ThreadManagementService.ts";
import { listThreadPage } from "../mcp/threadListPage.ts";
import * as ProjectionStore from "./ProjectionStore.ts";
import {
  createD10Thread,
  driver,
  layerTest,
  modelSelection,
  providerInstanceId,
} from "./ProjectionStore.testkit.ts";

it.effect("thread-list pages count and order active threads before decoding their shells", () =>
  Effect.gen(function* () {
    const store = yield* ProjectionStore.ProjectionStoreV2;
    const sql = yield* SqlClient.SqlClient;
    for (const suffix of ["page-a", "page-b", "page-c"]) yield* createD10Thread(suffix);
    yield* sql`
      UPDATE orchestration_v2_projection_threads
      SET project_id = 'project:page',
          payload_json = json_set(payload_json, '$.projectId', 'project:page')
      WHERE thread_id IN ('thread:page-a', 'thread:page-b', 'thread:page-c')
    `;
    const [original] = yield* sql<{ readonly payload_json: string }>`
      SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id = 'thread:page-a'
    `;
    yield* sql`
      UPDATE orchestration_v2_projection_threads SET payload_json = '{invalid'
      WHERE thread_id = 'thread:page-a'
    `;
    const first = yield* store.listMcpThreadPage({
      projectId: ProjectId.make("project:page"),
      includeSubagents: true,
      offset: 0,
      limit: 2,
    });
    assert.equal(first.total, 3);
    assert.deepEqual(
      first.threads.map((thread) => thread.id),
      ["thread:page-c", "thread:page-b"],
    );
    yield* sql`UPDATE orchestration_v2_projection_threads SET payload_json = ${original!.payload_json}
      WHERE thread_id = 'thread:page-a'`;
    yield* sql`UPDATE orchestration_v2_projection_threads
      SET payload_json = json_set(payload_json, '$.settledOverride', 'settled')
      WHERE thread_id = 'thread:page-b'`;
    const settled = yield* store.listMcpThreadPage({
      projectId: ProjectId.make("project:page"),
      includeSubagents: true,
      settled: true,
      offset: 0,
      limit: 2,
    });
    assert.equal(settled.total, 1);
    assert.deepEqual(
      settled.threads.map((thread) => thread.id),
      ["thread:page-b"],
    );
    yield* sql`UPDATE orchestration_v2_projection_threads SET payload_json = '{invalid'
      WHERE thread_id = 'thread:page-a'`;
    const second = yield* store
      .listMcpThreadPage({
        projectId: ProjectId.make("project:page"),
        includeSubagents: true,
        offset: 2,
        limit: 1,
      })
      .pipe(Effect.flip);
    assert.equal(second._tag, "ProjectionStoreReadError");
  }).pipe(Effect.provide(layerTest)),
);

it.live("filtered batches share a reader snapshot while a writer changes a title", () =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const directory = yield* fs.makeTempDirectoryScoped({ prefix: "goat-mcp-page-" });
    const filename = path.join(directory, "state.sqlite");
    const writer = yield* Effect.acquireRelease(
      Effect.sync(() => new NodeSqlite.DatabaseSync(filename)),
      (db) => Effect.sync(() => db.close()),
    );
    yield* Effect.sync(() =>
      writer.exec(`
      PRAGMA journal_mode = WAL;
      CREATE TABLE orchestration_v2_projection_threads (
        thread_id TEXT PRIMARY KEY, updated_at TEXT, title TEXT, deleted_at TEXT, archived_at TEXT
      );
      WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 500)
      INSERT INTO orchestration_v2_projection_threads
        SELECT 'thread:snapshot-' || printf('%03d', i), '2026-10-13T00:00:00.000Z', 'fixture', NULL, NULL FROM n;
    `),
    );
    yield* Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient;
      let batches = 0;
      const page = yield* selectPage(
        sql,
        (options) =>
          Effect.gen(function* () {
            const rows = yield* sql<{ thread_id: string; title: string }>`
          SELECT thread_id, title FROM orchestration_v2_projection_threads
          WHERE thread_id IN (SELECT value FROM json_each(${JSON.stringify(options.threadIds)}))
        `;
            if (++batches === 1) {
              writer.exec(
                "UPDATE orchestration_v2_projection_threads SET title = 'changed' WHERE thread_id = 'thread:snapshot-000'",
              );
            }
            return Effect.succeed({
              schemaVersion: 1,
              snapshotSequence: 0,
              threads: rows.map((row) => ({
                ...liveThreadShell(ThreadId.make(row.thread_id)),
                title: row.title,
              })),
              archivedThreads: [],
            } as unknown as ProjectionStore.ShellSnapshotRead);
          }),
        {
          includeSubagents: true,
          offset: 500,
          limit: 1,
          matchesShell: (shell) => shell.title === "fixture",
        },
      ).pipe(NodeSqliteClient.readOnly);
      assert.equal(batches, 2);
      assert.equal(page.total, 501);
      assert.deepEqual(
        page.threads.map((thread) => thread.id),
        ["thread:snapshot-000"],
      );
      assert.equal(
        writer
          .prepare(
            "SELECT title FROM orchestration_v2_projection_threads WHERE thread_id = 'thread:snapshot-000'",
          )
          .get()?.title,
        "changed",
      );
    }).pipe(Effect.provide(NodeSqliteClient.layer({ filename, readerWorker: true })));
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);

it.live("interactive reads proceed while filtered scans hold reader transactions", () =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const directory = yield* fs.makeTempDirectoryScoped({ prefix: "goat-page-concurrency-" });
    const filename = path.join(directory, "state.sqlite");
    yield* Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient;
      yield* sql`PRAGMA journal_mode = WAL`;
      yield* sql`CREATE TABLE orchestration_v2_projection_threads (
        thread_id TEXT PRIMARY KEY, updated_at TEXT, deleted_at TEXT, archived_at TEXT
      )`;
      yield* sql`INSERT INTO orchestration_v2_projection_threads VALUES ('thread:scan', '2026-10-13T00:00:00.000Z', NULL, NULL)`;
      const entered = yield* Deferred.make<void>();
      const release = yield* Deferred.make<void>();
      let active = 0;
      let maxActive = 0;
      const readShells = () =>
        Effect.gen(function* () {
          yield* sql`SELECT thread_id FROM orchestration_v2_projection_threads`;
          active++;
          maxActive = Math.max(maxActive, active);
          if (active === 2) yield* Deferred.succeed(entered, undefined);
          yield* Deferred.await(release);
          active--;
          return Effect.succeed({
            schemaVersion: 1,
            snapshotSequence: 0,
            threads: [liveThreadShell(ThreadId.make("thread:scan"))],
            archivedThreads: [],
          } as unknown as ProjectionStore.ShellSnapshotRead);
        });
      const readPage = readOnReader((input: McpThreadPageInput) =>
        selectPage(sql, readShells, input),
      );
      const scans = yield* Effect.forEach(Array.from({ length: 4 }), () =>
        readPage({ includeSubagents: true, offset: 0, limit: 1, matchesShell: () => true }).pipe(
          (effect) => Effect.forkChild(effect, { startImmediately: true }),
        ),
      );
      yield* Deferred.await(entered);
      const interactive = yield* sql<{
        count: number;
      }>`SELECT COUNT(*) AS count FROM orchestration_v2_projection_threads`.pipe(
        NodeSqliteClient.readOnly,
      );
      assert.equal(interactive[0]?.count, 1);
      assert.equal(active, 2);
      yield* Deferred.succeed(release, undefined);
      yield* Effect.forEach(scans, Fiber.join);
      assert.equal(maxActive, 2);
    }).pipe(
      Effect.provide(NodeSqliteClient.layer({ filename, readerWorker: true, readerPoolSize: 4 })),
    );
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);

it.effect("a small page reads bounded rows from a large equal-timestamp group", () =>
  Effect.gen(function* () {
    const store = yield* ProjectionStore.ProjectionStoreV2;
    const sql = yield* SqlClient.SqlClient;
    const original = yield* createD10Thread("bounded-000");
    yield* sql`
      INSERT INTO orchestration_v2_projection_threads
        (thread_id, project_id, title, default_provider, provider_instance_id,
         runtime_mode, interaction_mode, created_at, updated_at, payload_json)
      WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000)
      SELECT 'thread:bounded-' || printf('%04d', i), project_id, title, default_provider,
        provider_instance_id, runtime_mode, interaction_mode, created_at,
        updated_at,
        json_set(payload_json, '$.id', 'thread:bounded-' || printf('%04d', i),
          '$.lineage.rootThreadId', 'thread:bounded-' || printf('%04d', i))
      FROM orchestration_v2_projection_threads, n WHERE thread_id = ${original}
    `;
    const pageSizes: number[] = [];
    const observedSql = new Proxy(sql, {
      apply(target, thisArg, args) {
        const statement = Reflect.apply(target, thisArg, args);
        if (
          Array.isArray(args[0]) &&
          args[0]
            .join("?")
            .includes("SELECT thread_id, updated_at FROM orchestration_v2_projection_threads")
        ) {
          return statement.pipe(
            Effect.tap((rows: unknown) =>
              Effect.sync(() => {
                if (!Array.isArray(rows)) throw new Error("candidate query did not return rows");
                pageSizes.push(rows.length);
              }),
            ),
          );
        }
        return statement;
      },
    });
    const page = yield* selectPage(observedSql, (options) => store.readShellSnapshot(options), {
      includeSubagents: true,
      offset: 0,
      limit: 10,
    });
    assert.equal(page.total, 1001);
    assert.equal(page.threads.length, 10);
    assert.deepEqual(pageSizes, [11]);
  }).pipe(Effect.provide(layerTest)),
);

it.effect(
  "SQL and memory agree across a mixed-case timestamp group larger than a candidate page",
  () =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const sql = yield* SqlClient.SqlClient;
      const original = yield* createD10Thread("tie-A000");
      yield* sql`
      INSERT INTO orchestration_v2_projection_threads
        (thread_id, project_id, title, default_provider, provider_instance_id,
         runtime_mode, interaction_mode, created_at, updated_at, payload_json)
      WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 510)
      SELECT 'thread:tie-' || CASE WHEN i % 2 = 0 THEN 'A' ELSE 'a' END || printf('%03d', i),
        project_id, title, default_provider, provider_instance_id, runtime_mode, interaction_mode,
        created_at, updated_at,
        json_set(payload_json, '$.id', 'thread:tie-' || CASE WHEN i % 2 = 0 THEN 'A' ELSE 'a' END || printf('%03d', i),
          '$.lineage.rootThreadId', 'thread:tie-' || CASE WHEN i % 2 = 0 THEN 'A' ELSE 'a' END || printf('%03d', i))
      FROM orchestration_v2_projection_threads, n WHERE thread_id = ${original}
    `;
      const input = { includeSubagents: true, offset: 495, limit: 12 };
      const actual = yield* store.listMcpThreadPage(input);
      const snapshot = yield* store.getShellSnapshot({ location: "active" });
      const expected = memoryPage(snapshot, input);
      assert.equal(actual.total, 511);
      assert.deepEqual(
        actual.threads.map((thread) => thread.id),
        expected.threads.map((thread) => thread.id),
      );
    }).pipe(Effect.provide(layerTest)),
);

it.effect(
  "a database reorder between filtered batches does not duplicate or omit a candidate",
  () =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const sql = yield* SqlClient.SqlClient;
      const original = yield* createD10Thread("batch-000");
      yield* sql`
      INSERT INTO orchestration_v2_projection_threads
        (thread_id, project_id, title, default_provider, provider_instance_id,
         runtime_mode, interaction_mode, created_at, updated_at, payload_json)
      WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500)
      SELECT 'thread:batch-' || printf('%03d', i), project_id, title, default_provider, provider_instance_id,
        runtime_mode, interaction_mode, created_at, updated_at,
        json_set(payload_json, '$.id', 'thread:batch-' || printf('%03d', i),
          '$.lineage.rootThreadId', 'thread:batch-' || printf('%03d', i))
      FROM orchestration_v2_projection_threads, n WHERE thread_id = ${original}
    `;
      let moved = false;
      const move = () => {
        if (moved) return Effect.void;
        moved = true;
        return sql`
          UPDATE orchestration_v2_projection_threads
          SET updated_at = '2027-01-01T00:00:00.000Z',
              payload_json = json_set(payload_json, '$.updatedAt', '2027-01-01T00:00:00.000Z')
          WHERE thread_id = ${original}`;
      };
      const threads = {
        listMcpThreadPage: (input: Parameters<typeof store.listMcpThreadPage>[0]) =>
          store
            .listMcpThreadPage(input)
            .pipe(Effect.tap(() => (input.limit > 0 ? move() : Effect.void))),
        getShellSnapshot: (options: Parameters<typeof store.getShellSnapshot>[0]) =>
          store.getShellSnapshot(options).pipe(Effect.tap(move)),
      } as unknown as ThreadManagementService.ThreadManagementService["Service"];
      const result = yield* listThreadPage(
        threads,
        { titleContains: "fixture" },
        { includeSubagents: true, offset: 498, limit: 3 },
        0,
      );
      assert.equal(result.total, 501);
      assert.deepEqual(
        result.threads.map((thread) => thread.id),
        ["thread:batch-002", "thread:batch-001", "thread:batch-000"],
      );
    }).pipe(Effect.provide(layerTest)),
);

it.effect.each([
  ["SQL", layerTest],
  ["memory", ProjectionStore.layerMemory],
] as const)("%s pages preserve numeric offset behavior as threads are inserted", ([, layer]) =>
  Effect.gen(function* () {
    const store = yield* ProjectionStore.ProjectionStoreV2;
    for (const suffix of ["order-a", "order-b", "order-c"]) yield* createD10Thread(suffix);
    const first = yield* store.listMcpThreadPage({ includeSubagents: true, offset: 0, limit: 2 });
    assert.equal(first.total, 3);
    assert.deepEqual(
      first.threads.map((thread) => thread.id),
      ["thread:order-c", "thread:order-b"],
    );
    yield* createD10Thread("order-d");
    const second = yield* store.listMcpThreadPage({ includeSubagents: true, offset: 2, limit: 2 });
    assert.equal(second.total, 4);
    assert.deepEqual(
      second.threads.map((thread) => thread.id),
      ["thread:order-b", "thread:order-a"],
    );
  }).pipe(Effect.provide(layer)),
);

it.effect.each([
  ["SQL", layerTest],
  ["memory", ProjectionStore.layerMemory],
] as const)("%s breaks equal-timestamp ties using binary id ordering", ([, layer]) =>
  Effect.gen(function* () {
    const store = yield* ProjectionStore.ProjectionStoreV2;
    for (const suffix of ["case-A", "case-a", "case-B", "case-b"]) yield* createD10Thread(suffix);
    const ids = ["thread:case-A", "thread:case-a", "thread:case-B", "thread:case-b"].toSorted(
      (left, right) => (right < left ? -1 : right > left ? 1 : 0),
    );
    const first = yield* store.listMcpThreadPage({ includeSubagents: true, offset: 0, limit: 2 });
    const second = yield* store.listMcpThreadPage({ includeSubagents: true, offset: 2, limit: 2 });
    assert.equal(first.total, 4);
    assert.deepEqual(
      [...first.threads, ...second.threads].map((thread) => thread.id),
      ids,
    );
  }).pipe(Effect.provide(layer)),
);

it.effect.each([
  ["SQL", layerTest],
  ["memory", ProjectionStore.layerMemory],
] as const)("%s pages filter active run statuses before decoding", ([, layer]) =>
  Effect.gen(function* () {
    const store = yield* ProjectionStore.ProjectionStoreV2;
    yield* createD10Thread("status-idle");
    const threadId = yield* createD10Thread("status-running");
    const now = yield* DateTime.now;
    const runId = RunId.make("run:status-running");
    const nodeId = NodeId.make("node:status-running");
    yield* store.apply({
      id: EventId.make("event:status-running"),
      type: "run.created",
      threadId,
      runId,
      nodeId,
      driver,
      providerInstanceId,
      occurredAt: now,
      payload: {
        id: runId,
        threadId,
        ordinal: 1,
        providerInstanceId,
        modelSelection,
        providerThreadId: null,
        userMessageId: MessageId.make("message:status-running"),
        rootNodeId: nodeId,
        activeAttemptId: null,
        status: "running",
        requestedAt: now,
        startedAt: now,
        completedAt: null,
        checkpointId: null,
        contextHandoffId: null,
      },
    });
    const page = yield* store.listMcpThreadPage({
      includeSubagents: true,
      statuses: ["running"],
      offset: 0,
      limit: 10,
    });
    assert.equal(page.total, 1);
    assert.deepEqual(
      page.threads.map((thread) => thread.id),
      [threadId],
    );
  }).pipe(Effect.provide(layer)),
);
