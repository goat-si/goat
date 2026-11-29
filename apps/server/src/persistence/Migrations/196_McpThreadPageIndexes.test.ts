import { assert, it } from "@effect/vitest";
import * as NodeSqliteClient from "@goat/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import { runMigrations } from "../Migrations.ts";

it.effect("upgrades active thread paging indexes and seeks in both scopes", () =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    yield* runMigrations({ toMigrationInclusive: 195 });
    const indexes = [
      "orchestration_v2_threads_active_page_idx",
      "orchestration_v2_threads_active_project_page_idx",
    ] as const;
    for (const name of indexes) {
      assert.isEmpty(yield* sql`SELECT name FROM sqlite_schema WHERE name = ${name}`);
    }
    assert.deepStrictEqual(yield* runMigrations({ toMigrationInclusive: 196 }), [
      [196, "McpThreadPageIndexes"],
    ]);
    for (const [project, index] of [
      [false, indexes[0]],
      [true, indexes[1]],
    ] as const) {
      for (const continuation of [false, true]) {
        const statement = `SELECT thread_id, updated_at FROM orchestration_v2_projection_threads
          WHERE deleted_at IS NULL AND archived_at IS NULL
          ${project ? "AND project_id = 'project:test'" : ""}
          ${continuation ? "AND (updated_at, thread_id) < ('2026-01-01', 'thread:test')" : ""}
          ORDER BY updated_at DESC, thread_id DESC LIMIT 500`;
        const plan = yield* sql.unsafe<{ readonly detail: string }>(
          `EXPLAIN QUERY PLAN ${statement}`,
        );
        const details = plan.map((row) => row.detail).join("; ");
        assert.include(details, index);
        assert.notInclude(details, "USE TEMP B-TREE");
        if (continuation) assert.include(details, "(updated_at,thread_id)<(?,?)");
      }
    }
    assert.isEmpty(yield* runMigrations({ toMigrationInclusive: 196 }));
  }).pipe(Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" }))),
);
