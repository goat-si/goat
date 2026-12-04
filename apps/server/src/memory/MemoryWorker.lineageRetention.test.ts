import { assert, describe, it } from "@effect/vitest";
import * as M from "@goat/contracts";
import * as Clock from "effect/Clock";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import * as Quota from "./MemoryQuotaService.ts";
import * as Store from "./MemoryStore.ts";
import * as Worker from "./MemoryWorker.ts";
import { decodeOperation, environmentId, id, live, now, space } from "./MemoryWorker.testkit.ts";

describe("MemoryWorker lineage retention", () => {
  it.effect(
    "diagnostics report lineage tables in largestMemoryTables without breaking MemoryStorageTable, and maintenance prunes deleted threads",
    () =>
      Effect.gen(function* () {
        const sql = yield* SqlClient.SqlClient;
        const store = yield* Store.MemoryStore;
        const quota = yield* Quota.MemoryQuotaService;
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
        // Keep MemoryStorageTable unchanged for wire compatibility with older clients.
        const beforeMeasure = yield* store.measureAllocation();
        const sampleTableNames = beforeMeasure.tables.map((t) => t.table);
        assert.notInclude(sampleTableNames as readonly string[], "memory_thread_lineages");
        assert.notInclude(sampleTableNames as readonly string[], "memory_thread_lineage_revisions");
        // All memory_* tables (including lineage revisions) are visible to store-full diagnostics.
        const allTables = yield* store.largestMemoryTables(64);
        assert.include(
          allTables.map((t) => t.table),
          "memory_thread_lineage_revisions",
        );
        // Populate many lineage revisions so memory_thread_lineage_revisions is among the top 3 tables
        // and verify MemoryCapacityError.largestTables surfaces it on a store-budget refusal.
        const bulkRevs = Array.from({ length: 400 }, (_, i) =>
          M.MemoryRevisionId.make(id(26000 + i)),
        );
        yield* store.appendThreadLineage(
          { environmentId, threadId: deletedThread },
          space,
          bulkRevs,
        );
        const top3 = yield* store.largestMemoryTables(3);
        assert.include(
          top3.map((t) => t.table),
          "memory_thread_lineage_revisions",
        );
        const sampleAt = DateTime.makeUnsafe(yield* Clock.currentTimeMillis);
        yield* store.recordSample(environmentId, {
          measuredAtUtc: DateTime.formatIso(sampleAt),
          utcDay: DateTime.formatIsoDateUtc(sampleAt),
          status: "partial",
          memoryLogicalBytes: 1024,
          memoryAllocatedBytes: M.MEMORY_STORE_BUDGET_BYTES,
          ftsAllocatedBytes: null,
          dbFileBytes: M.MEMORY_STORE_BUDGET_BYTES + 4096,
          walBytes: null,
          freelistBytes: 0,
          tables: [],
        });
        const op = yield* decodeOperation({
          protocolVersion: 1,
          memorySpaceId: space,
          memoryId: M.MemoryId.make(id(27000)),
          operationId: M.MemoryOperationId.make(id(27001)),
          originEnvironmentId: environmentId,
          expectedHeads: [],
          kind: "upsert",
          revision: {
            memorySpaceId: space,
            memoryId: M.MemoryId.make(id(27000)),
            revisionId: M.MemoryRevisionId.make(id(27002)),
            operationId: M.MemoryOperationId.make(id(27001)),
            parents: [],
            scope: { kind: "user" },
            payloadRef: M.MemoryRevisionId.make(id(27002)),
            assertionKind: "inference",
            provenance: { environmentId },
            createdAtUtc: now,
          },
          payload: { text: "blocked by full store", evidence: [], derivedFromMemoryRevisions: [] },
        });
        const refusal = yield* Effect.flip(
          quota.withAdmission(
            { operation: op, admission: Store.localIntent, environmentId },
            Effect.void,
          ),
        );
        assert.strictEqual(refusal._tag, "MemoryCapacityError");
        if (refusal._tag === "MemoryCapacityError") {
          assert.include(
            (refusal.largestTables ?? []).map((t) => t.table),
            "memory_thread_lineage_revisions",
          );
        }
        // Maintenance sweep prunes deleted-thread lineage while keeping live threads intact.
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
