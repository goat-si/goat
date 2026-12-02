import { assert, it } from "@effect/vitest";
import * as NodeSqliteClient from "@goat/shared/nodeSqliteClient";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import * as Statement from "effect/sql/Statement";

import * as ProjectionStore from "../../orchestration-v2/ProjectionStore.ts";
import { runMigrations } from "../Migrations.ts";

it.effect(
  "upgrades active shell index and older-settled indexes and uses them in query plans",
  () =>
    Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient;
      yield* runMigrations({ toMigrationInclusive: 196 });
      const indexes = [
        "orchestration_v2_projection_threads_active_shell_idx",
        "orchestration_v2_projection_threads_active_settled_idx",
        "orchestration_v2_projection_runs_active_status_idx",
        "orchestration_v2_projection_runtime_requests_pending_thread_idx",
      ] as const;
      for (const name of indexes) {
        assert.isEmpty(yield* sql`SELECT name FROM sqlite_schema WHERE name = ${name}`);
      }
      assert.deepStrictEqual(yield* runMigrations({ toMigrationInclusive: 197 }), [
        [197, "ActiveShellIndexIndexes"],
      ]);
      for (const name of indexes) {
        assert.lengthOf(yield* sql`SELECT name FROM sqlite_schema WHERE name = ${name}`, 1);
      }

      const store = yield* ProjectionStore.ProjectionStoreV2.pipe(
        Effect.provide(ProjectionStore.layer),
      );
      const captureStatements = <A, E>(effect: Effect.Effect<A, E>) =>
        Effect.gen(function* () {
          const statements: Array<readonly [string, ReadonlyArray<unknown>]> = [];
          yield* effect.pipe(
            Effect.provideService(Statement.CurrentTransformer, (statement) => {
              statements.push(statement.compile());
              return Effect.succeed(statement);
            }),
          );
          return statements;
        });

      const explainAll = (statements: ReadonlyArray<readonly [string, ReadonlyArray<unknown>]>) =>
        Effect.forEach(statements, ([query, params]) =>
          sql
            .unsafe<{ readonly detail: string }>(`EXPLAIN QUERY PLAN ${query}`, params)
            .pipe(Effect.map((rows) => rows.map((row) => row.detail).join("; "))),
        ).pipe(Effect.map((plans) => plans.join("\n")));

      const indexPlan = yield* explainAll(yield* captureStatements(store.listActiveShellIndex()));
      assert.include(indexPlan, "orchestration_v2_projection_threads_active_shell_idx");
      assert.include(indexPlan, "orchestration_v2_projection_runs_active_status_idx");
      assert.include(indexPlan, "orchestration_v2_projection_runtime_requests_pending_thread_idx");
      assert.include(indexPlan, "orchestration_v2_projection_turn_items_handoff_idx");
      assert.include(indexPlan, "orchestration_v2_projection_turn_items_shell_pending_idx");
      assert.include(indexPlan, "orchestration_v2_projection_provider_threads_activity_idx");
      assert.notInclude(indexPlan, "USE TEMP B-TREE");

      const olderPagePlan = yield* explainAll(
        yield* captureStatements(
          store.listOlderSettledThreads({
            before: { settledAt: DateTime.formatIso(DateTime.makeUnsafe("2026-10-01T00:00:00Z")) },
            limit: 25,
          }),
        ),
      );
      assert.include(olderPagePlan, "orchestration_v2_projection_threads_active_settled_idx");
      assert.notInclude(olderPagePlan, "USE TEMP B-TREE");

      assert.isEmpty(yield* runMigrations({ toMigrationInclusive: 197 }));
    }).pipe(Effect.scoped, Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" }))),
);
