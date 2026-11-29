import { assert, it } from "@effect/vitest";
import { ThreadId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import * as ProjectionStore from "./ProjectionStore.ts";
import {
  createD10Thread,
  layerTest,
  queryPlanFor,
  traceSqlStatements,
} from "./ProjectionStore.testkit.ts";

it.effect(
  "finds exact worktree sharers using the path index, including archived only when requested",
  () =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const sql = yield* SqlClient.SqlClient;
      for (const [name, path, archived, deleted] of [
        ["active", "/Work/tree", false, false],
        ["archived", "/Work/tree", true, false],
        ["case", "/work/tree", false, false],
        ["slash", "/Work/tree/", false, false],
        ["deleted", "/Work/tree", false, true],
      ] as const) {
        const id = yield* createD10Thread(name);
        yield* sql`UPDATE orchestration_v2_projection_threads
        SET payload_json = json_set(payload_json, '$.worktreePath', ${path}, '$.archivedAt', ${archived ? "2026-01-01T00:00:00.000Z" : null}),
            deleted_at = ${deleted ? "2026-01-01T00:00:00.000Z" : null}
        WHERE thread_id = ${id}`;
      }
      const { statements, tracer } = traceSqlStatements();
      const ids = yield* store
        .getThreadIdsSharingWorktree("/Work/tree", { includeArchived: true })
        .pipe(Effect.withTracer(tracer));
      assert.deepEqual([...ids].sort(), [
        ThreadId.make("thread:active"),
        ThreadId.make("thread:archived"),
      ]);
      assert.deepEqual(yield* store.getThreadIdsSharingWorktree("/Work/tree"), [
        ThreadId.make("thread:active"),
      ]);
      assert.include(
        yield* queryPlanFor(statements, "threads"),
        "orchestration_v2_projection_threads_worktree_path_key_idx",
      );
    }).pipe(Effect.provide(layerTest)),
);
