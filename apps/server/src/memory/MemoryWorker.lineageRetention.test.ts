import { assert, describe, it } from "@effect/vitest";
import * as M from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import * as Store from "./MemoryStore.ts";
import * as Worker from "./MemoryWorker.ts";
import { environmentId, id, live, now, space } from "./MemoryWorker.testkit.ts";

describe("MemoryWorker lineage retention", () => {
  it.effect(
    "maintenance reports lineage tables and prunes lineage rows for deleted threads while keeping live threads",
    () =>
      Effect.gen(function* () {
        const sql = yield* SqlClient.SqlClient;
        const store = yield* Store.MemoryStore;
        const worker = yield* Worker.MemoryWorker;
        const liveThread = M.ThreadId.make("live-lineage-thread");
        const deletedThread = M.ThreadId.make("deleted-lineage-thread");
        yield* sql`INSERT INTO orchestration_v2_projection_threads (thread_id,deleted_at) VALUES
          (${liveThread},NULL),
          (${deletedThread},${now})`;
        const rev1 = M.MemoryRevisionId.make(id(25001));
        const rev2 = M.MemoryRevisionId.make(id(25002));
        yield* store.appendThreadLineage({ environmentId, threadId: liveThread }, space, [rev1]);
        yield* store.appendThreadLineage({ environmentId, threadId: deletedThread }, space, [
          rev1,
          rev2,
        ]);
        const beforeMeasure = yield* store.measureAllocation();
        const tableNames = beforeMeasure.tables.map((t) => t.table);
        assert.include(tableNames, "memory_thread_lineages");
        assert.include(tableNames, "memory_thread_lineage_revisions");
        const lineageBefore = beforeMeasure.tables.find(
          (t) => t.table === "memory_thread_lineage_revisions",
        );
        assert.strictEqual(lineageBefore?.rowCount, 3);
        yield* worker.sweepDue();
        assert.deepStrictEqual(
          (yield* store.readThreadLineage({ environmentId, threadId: liveThread }, space))
            .revisions,
          [rev1],
        );
        assert.lengthOf(
          yield* sql`SELECT 1 FROM memory_thread_lineages WHERE thread_id=${deletedThread}`,
          0,
        );
        assert.lengthOf(
          yield* sql`SELECT 1 FROM memory_thread_lineage_revisions WHERE thread_id=${deletedThread}`,
          0,
        );
        const afterMeasure = yield* store.measureAllocation();
        const lineageAfter = afterMeasure.tables.find(
          (t) => t.table === "memory_thread_lineage_revisions",
        );
        assert.strictEqual(lineageAfter?.rowCount, 1);
        // Verify usage_local_provenance_bytes counters stay accurate after pruning.
        const envCounter = (yield* sql<{
          value: number;
        }>`SELECT value FROM memory_quota_counters WHERE space='_usage_environment' AND dimension='usage_local_provenance_bytes' AND scope_key=''`)[0]!
          .value;
        const expectedBytes = (yield* sql<{ bytes: number }>`SELECT
            (SELECT coalesce(sum(32+length(CAST(environment_id AS BLOB))+length(CAST(thread_id AS BLOB))+length(CAST(space AS BLOB))),0) FROM memory_thread_lineages)
            +(SELECT coalesce(sum(96+length(CAST(environment_id AS BLOB))+length(CAST(thread_id AS BLOB))+length(CAST(revision_id AS BLOB))),0) FROM memory_thread_lineage_revisions)
            AS bytes`)[0]!.bytes;
        assert.strictEqual(envCounter, expectedBytes);
      }).pipe(Effect.provide(live())),
  );
});
