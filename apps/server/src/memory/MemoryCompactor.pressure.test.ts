import { assert, describe, it } from "@effect/vitest";
import * as M from "@goat/contracts";
import * as Clock from "effect/Clock";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as TestClock from "effect/testing/TestClock";
import * as Layer from "effect/Layer";
import * as SqlClient from "effect/sql/SqlClient";
import { checkUsage } from "./MemoryUsageScan.testkit.ts";
import * as Store from "./MemoryStore.ts";
import * as Quota from "./MemoryQuotaService.ts";
import * as Service from "./MemoryService.ts";
import * as Hub from "./MemoryHubService.ts";
import * as Compactor from "./MemoryCompactor.ts";
import {
  id,
  space,
  memoryId,
  hubEnv,
  core,
  memberEnv,
  principal,
  live,
  seed,
  push,
} from "./MemoryCompactor.testkit.ts";

// Fixture operations carry this creation time; events age from it, hub operations from the clock.
const fixtureTime = Date.parse("2026-10-14T00:00:00.000Z");

describe("MemoryCompactor pressure", () => {
  it.effect("only operations the checkpoint covers set the next cleanup time", () =>
    Effect.gen(function* () {
      yield* TestClock.setTime(fixtureTime);
      yield* seed;
      yield* push();
      const store = yield* Store.MemoryStore;
      const observed = Store.MemoryStore.of({
        ...store,
        storeBudgetBytes: () =>
          Effect.succeed({ bytes: M.MEMORY_STORE_TARGET_BYTES, basis: "used" as const }),
      });
      const compactor = yield* Compactor.make.pipe(
        Effect.provideService(Store.MemoryStore, observed),
        Effect.provideService(Hub.MemoryHubConfiguration, {
          read: Effect.succeed({ memorySpaceId: space, hubEnvironmentId: hubEnv }),
        }),
      );
      yield* compactor.reclaim(principal());
      const now = yield* Clock.currentTimeMillis;
      const sql = yield* SqlClient.SqlClient;
      // More uncovered young rows than one page, all older than the covered one, are paged past.
      yield* sql`WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<300) INSERT INTO memory_hub_operations(hub_sequence,space,operation_id,memory_id,origin_environment,operation_digest,entry_json,committed_at) SELECT -i,${space},printf('00000000-0000-4000-8000-%012d',i+200000),${memoryId},${hubEnv},${"e".repeat(64)},'{}',${now - 1} FROM n`;
      const covered = yield* store.transact(store.pressureEligibilityTx(space, now));
      assert.strictEqual(covered.nextEligibleAtMs, now + M.MEMORY_LOG_PRESSURE_RETENTION_MS);
      yield* sql`DELETE FROM memory_hub_operations WHERE space=${space}`;
      yield* sql`INSERT INTO memory_hub_operations(hub_sequence,space,operation_id,memory_id,origin_environment,operation_digest,entry_json,committed_at) VALUES (0,${space},'00000000-0000-4000-8000-000000999999',${memoryId},${hubEnv},${"d".repeat(64)},'{}',${now})`;
      const uncovered = yield* store.transact(store.pressureEligibilityTx(space, now));
      assert.isNull(uncovered.nextEligibleAtMs);
    }).pipe(Effect.provide(live)),
  );
  it.effect("pressure compaction keeps the event an undelivered report still reads", () =>
    Effect.gen(function* () {
      yield* TestClock.setTime(fixtureTime);
      yield* seed;
      const accepted = yield* push();
      const operationId = accepted.receipts[0]!.operationId;
      const sql = yield* SqlClient.SqlClient;
      yield* sql`INSERT INTO memory_report_outbox(report_id,space,memory_id,operation_id,resolving_environment_id,outcome,state,created_at) VALUES ('pressure-report',${space},${memoryId},${operationId},${hubEnv},'failed','pending',0)`;
      yield* TestClock.adjust(86_400_001);
      const store = yield* Store.MemoryStore;
      const observed = Store.MemoryStore.of({
        ...store,
        storeBudgetBytes: () =>
          Effect.succeed({ bytes: M.MEMORY_STORE_TARGET_BYTES, basis: "used" as const }),
      });
      const compactor = yield* Compactor.make.pipe(
        Effect.provideService(Store.MemoryStore, observed),
        Effect.provideService(Hub.MemoryHubConfiguration, {
          read: Effect.succeed({ memorySpaceId: space, hubEnvironmentId: hubEnv }),
        }),
      );
      yield* compactor.reclaim(principal());
      assert.lengthOf(yield* sql`SELECT 1 FROM memory_events WHERE operation_id=${operationId}`, 1);
      assert.lengthOf(
        yield* sql`SELECT 1 FROM memory_hub_operations WHERE operation_id=${operationId}`,
        0,
      );
    }).pipe(Effect.provide(live)),
  );
  it.effect("a lagging member bootstraps after pressure compaction and converges", () =>
    Effect.gen(function* () {
      yield* seed;
      yield* push();
      yield* TestClock.adjust(86_400_001);
      const store = yield* Store.MemoryStore;
      const observed = Store.MemoryStore.of({
        ...store,
        storeBudgetBytes: () =>
          Effect.succeed({ bytes: M.MEMORY_STORE_TARGET_BYTES, basis: "used" as const }),
      });
      const compactor = yield* Compactor.make.pipe(
        Effect.provideService(Store.MemoryStore, observed),
        Effect.provideService(Hub.MemoryHubConfiguration, {
          read: Effect.succeed({ memorySpaceId: space, hubEnvironmentId: hubEnv }),
        }),
      );
      const result = yield* compactor.compact(principal());
      assert.isAbove(result.compaction.removedRows, 0);
      const hub = yield* Hub.MemoryHubService;
      const joined = yield* hub.join(
        { protocolVersion: 1, memorySpaceId: space, environmentId: memberEnv },
        principal(memberEnv),
      );
      const pulled = yield* hub.pull(
        {
          protocolVersion: 1,
          memorySpaceId: space,
          environmentId: memberEnv,
          afterSequence: 0,
          limit: 100,
          snapshotToken: joined.snapshotToken,
        },
        principal(memberEnv),
      );
      const page = pulled.checkpoint!;
      yield* Effect.gen(function* () {
        const replica = yield* Store.MemoryStore;
        const input = {
          memorySpaceId: space,
          hubEnvironmentId: hubEnv,
          checkpointId: "pressure-replica",
          expectedSnapshotToken: "pressure-token",
          expectedCheckpointSequence: page.checkpointSequence,
        };
        yield* replica.transact(
          replica.advanceBootstrapTx({
            ...input,
            expectedState: "unbound",
            nextState: "staging",
            snapshotToken: input.expectedSnapshotToken,
            checkpointSequence: input.expectedCheckpointSequence,
            nextCursor: null,
          }),
        );
        yield* replica.installCheckpointPage({ ...input, page });
        yield* replica.completeCheckpoint({ ...input, pageCount: 1 });
        const original = yield* store.loadAggregate(space, memoryId, { heads: true });
        const recovered = yield* replica.loadAggregate(space, memoryId, { heads: true });
        assert.deepStrictEqual(recovered.heads, original.heads);
        const headPayloads = (aggregate: typeof original) =>
          aggregate.revisions
            .filter((pair) => aggregate.heads.includes(pair.revision.revisionId))
            .map((pair) => pair.payload);
        assert.deepStrictEqual(headPayloads(recovered), headPayloads(original));
        assert.isNotEmpty(headPayloads(recovered));
      }).pipe(Effect.provide(Layer.fresh(core)));
    }).pipe(checkUsage, Effect.provide(live)),
  );
  it.effect("a page of uncovered candidates does not hide covered rows behind it", () =>
    Effect.gen(function* () {
      yield* seed;
      const sql = yield* SqlClient.SqlClient;
      yield* sql`WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<256) INSERT INTO memory_hub_operations(space,operation_id,memory_id,origin_environment,operation_digest,entry_json,committed_at) SELECT ${space},printf('00000000-0000-4000-8000-%012d',i+100000),${memoryId},${hubEnv},${"c".repeat(64)},'{}',0 FROM n`;
      const accepted = yield* push();
      yield* TestClock.adjust(86_400_001);
      const store = yield* Store.MemoryStore;
      const observed = Store.MemoryStore.of({
        ...store,
        storeBudgetBytes: () =>
          Effect.succeed({ bytes: M.MEMORY_STORE_TARGET_BYTES, basis: "used" as const }),
      });
      const compactor = yield* Compactor.make.pipe(
        Effect.provideService(Store.MemoryStore, observed),
        Effect.provideService(Hub.MemoryHubConfiguration, {
          read: Effect.succeed({ memorySpaceId: space, hubEnvironmentId: hubEnv }),
        }),
      );
      yield* compactor.reclaim(principal());
      assert.lengthOf(
        yield* sql`SELECT 1 FROM memory_hub_operations WHERE operation_id=${accepted.receipts[0]!.operationId}`,
        0,
      );
      assert.strictEqual(
        (yield* sql<{
          count: number;
        }>`SELECT count(*) AS count FROM memory_hub_operations WHERE space=${space}`)[0]!.count,
        256,
      );
    }).pipe(checkUsage, Effect.provide(live)),
  );
  it.effect("a live checkpoint handle holds the floor during pressure compaction", () =>
    Effect.gen(function* () {
      yield* seed;
      const store = yield* Store.MemoryStore;
      const hub = yield* Hub.MemoryHubService;
      const observed = Store.MemoryStore.of({
        ...store,
        storeBudgetBytes: () =>
          Effect.succeed({ bytes: M.MEMORY_STORE_TARGET_BYTES, basis: "used" as const }),
      });
      const compactor = yield* Compactor.make.pipe(
        Effect.provideService(Store.MemoryStore, observed),
        Effect.provideService(Hub.MemoryHubConfiguration, {
          read: Effect.succeed({ memorySpaceId: space, hubEnvironmentId: hubEnv }),
        }),
      );
      yield* compactor.compact(principal());
      yield* TestClock.adjust(86_400_001);
      yield* hub.join(
        { protocolVersion: 1, memorySpaceId: space, environmentId: memberEnv },
        principal(memberEnv),
      );
      yield* push();
      const status = yield* compactor.compact(principal());
      const sql = yield* SqlClient.SqlClient;
      assert.strictEqual(status.retentionFloor, 0);
      assert.include(status.compaction.blockedReasons, "checkpoint_pinned");
      assert.lengthOf(yield* sql`SELECT 1 FROM memory_hub_operations WHERE space=${space}`, 1);
    }).pipe(checkUsage, Effect.provide(live)),
  );
  it.effect("under target the 30-day log retention still applies", () =>
    Effect.gen(function* () {
      yield* seed;
      yield* push();
      yield* TestClock.adjust(86_400_001);
      const status = yield* (yield* Compactor.MemoryCompactor).compact(principal());
      const sql = yield* SqlClient.SqlClient;
      assert.strictEqual(status.compaction.removedRows, 0);
      assert.lengthOf(yield* sql`SELECT 1 FROM memory_hub_operations WHERE space=${space}`, 1);
    }).pipe(checkUsage, Effect.provide(live)),
  );
  it.effect(
    "over target, pressure compaction removes covered day-old operations and keeps current state",
    () =>
      Effect.gen(function* () {
        yield* TestClock.setTime(fixtureTime);
        yield* seed;
        const receipt = yield* push();
        const sql = yield* SqlClient.SqlClient;
        const store = yield* Store.MemoryStore;
        const observed = Store.MemoryStore.of({
          ...store,
          storeBudgetBytes: () =>
            Effect.succeed({ bytes: M.MEMORY_STORE_TARGET_BYTES, basis: "used" as const }),
        });
        const compactor = yield* Compactor.make.pipe(
          Effect.provideService(Store.MemoryStore, observed),
          Effect.provideService(Hub.MemoryHubConfiguration, {
            read: Effect.succeed({ memorySpaceId: space, hubEnvironmentId: hubEnv }),
          }),
        );
        const before =
          yield* sql`SELECT heads_json,payload_ref FROM memory_items WHERE space=${space}`;
        yield* TestClock.adjust(86_400_001);
        const status = yield* compactor.compactIfNeeded(principal());
        assert.isAbove(status.compaction.removedRows, 0);
        assert.deepStrictEqual(
          yield* sql`SELECT heads_json,payload_ref FROM memory_items WHERE space=${space}`,
          before,
        );
        assert.lengthOf(yield* sql`SELECT 1 FROM memory_hub_operations WHERE space=${space}`, 0);
        assert.lengthOf(yield* sql`SELECT 1 FROM memory_events WHERE memory_space_id=${space}`, 0);
        assert.lengthOf(yield* sql`SELECT 1 FROM memory_compact_receipts WHERE space=${space}`, 1);
        assert.lengthOf(yield* sql`SELECT 1 FROM memory_payloads WHERE space=${space}`, 1);
        assert.deepStrictEqual(yield* push(), receipt);
      }).pipe(checkUsage, Effect.provide(live)),
  );
  it.effect(
    "under storage pressure, terminal outbox rows older than 24h are pruned while active, summary watermark, and pending-forget rows stay intact",
    () =>
      Effect.gen(function* () {
        yield* TestClock.setTime(fixtureTime);
        yield* seed;
        yield* push();
        const sql = yield* SqlClient.SqlClient;
        const store = yield* Store.MemoryStore;
        const oldAt = fixtureTime;
        const youngAt = fixtureTime + M.MEMORY_LOG_PRESSURE_RETENTION_MS - 1_000;
        const summaryMeta = (seq: number) =>
          JSON.stringify({
            kind: "summary",
            sourceThread: { environmentId: hubEnv, threadId: "live-thread" },
            sourceWatermark: { fromEventId: id(50), toEventId: id(51), throughSequence: seq },
            memoryId,
            operationId: id(52),
            revisionId: id(53),
            modelSelection: { instanceId: "codex", model: "fixture" },
          });
        const pendingForgetOpId = id(77001);
        yield* sql`INSERT INTO memory_pending_forget_intents (space,memory_id,operation_id,requested_at_utc,attempts,last_failure_code,operation_digest,submission_state)
          VALUES (${space},${memoryId},${pendingForgetOpId},'2026-10-14T00:00:00.000Z',0,'capacity_exceeded',${"f".repeat(64)},'rejected')`;
        // Old (>24h) terminal rows eligible under pressure
        yield* sql`INSERT INTO memory_outbox (id,space,memory_id,kind,status,metadata_json,next_attempt_at,terminal_at) VALUES
          ('old-sync-completed',${space},${memoryId},'sync','completed',${JSON.stringify({ operationId: id(77010) })},0,${oldAt}),
          ('old-resolve-failed',${space},${memoryId},'resolve','failed',${JSON.stringify({ operationId: id(77011) })},0,${oldAt}),
          ('old-revert-cancelled',${space},${memoryId},'revert_intent','cancelled',${JSON.stringify({ operationId: id(77012) })},0,${oldAt}),
          ('old-rebuild-completed',${space},${memoryId},'rebuild','completed',${JSON.stringify({ operationId: id(77013) })},0,${oldAt})`;
        // Protected rows: young (<24h), active, summary/consolidate watermarks, pending forget, thread hook
        yield* sql`INSERT INTO memory_outbox (id,space,memory_id,kind,status,metadata_json,next_attempt_at,terminal_at) VALUES
          ('young-sync-completed',${space},${memoryId},'sync','completed',${JSON.stringify({ operationId: id(77020) })},0,${youngAt}),
          ('active-sync-pending',${space},${memoryId},'sync','pending',${JSON.stringify({ operationId: id(77021) })},0,NULL),
          ('active-sync-retry',${space},${memoryId},'sync','retry',${JSON.stringify({ operationId: id(77022) })},0,NULL),
          ('active-sync-running',${space},${memoryId},'sync','running',${JSON.stringify({ operationId: id(77023) })},0,NULL),
          ('summary-watermark',${space},${memoryId},'summary','completed',${summaryMeta(42)},0,${oldAt}),
          ('consolidate-watermark',${space},${memoryId},'consolidate','completed',${summaryMeta(42)},0,${oldAt}),
          ('pending-forget-sync',${space},${memoryId},'sync','failed',${JSON.stringify({ operationId: pendingForgetOpId })},0,${oldAt}),
          ('memory:thread-hook','_worker',NULL,'rebuild','completed','{"kind":"threadHook","watermark":9}',0,NULL)`;
        yield* TestClock.adjust(M.MEMORY_LOG_PRESSURE_RETENTION_MS + 1);
        // Under target, 30-day retention still keeps day-old terminal outbox rows.
        yield* (yield* Compactor.MemoryCompactor).compact(principal());
        assert.lengthOf(yield* sql`SELECT 1 FROM memory_outbox WHERE id='old-sync-completed'`, 1);
        // Over target (pressure), day-old terminal rows are pruned while protected rows remain.
        const observed = Store.MemoryStore.of({
          ...store,
          storeBudgetBytes: () =>
            Effect.succeed({ bytes: M.MEMORY_STORE_TARGET_BYTES, basis: "used" as const }),
        });
        const compactor = yield* Compactor.make.pipe(
          Effect.provideService(Store.MemoryStore, observed),
          Effect.provideService(Hub.MemoryHubConfiguration, {
            read: Effect.succeed({ memorySpaceId: space, hubEnvironmentId: hubEnv }),
          }),
        );
        const now = yield* Clock.currentTimeMillis;
        const beforeEligibility = yield* store.transact(store.pressureEligibilityTx(space, now));
        assert.isAbove(beforeEligibility.eligibleLogicalBytes, 0);
        yield* compactor.reclaim(principal());
        const remainingIds = (yield* sql<{
          id: string;
        }>`SELECT id FROM memory_outbox ORDER BY id`).map((row) => row.id);
        assert.deepStrictEqual(remainingIds, [
          "active-sync-pending",
          "active-sync-retry",
          "active-sync-running",
          "consolidate-watermark",
          "memory:thread-hook",
          "pending-forget-sync",
          "summary-watermark",
          "young-sync-completed",
        ]);
        const summaryRow = (yield* sql<{
          seq: number;
        }>`SELECT json_extract(metadata_json,'$.sourceWatermark.throughSequence') AS seq FROM memory_outbox WHERE id='summary-watermark'`)[0]!;
        assert.strictEqual(summaryRow.seq, 42);
        const afterEligibility = yield* store.transact(store.pressureEligibilityTx(space, now));
        assert.strictEqual(afterEligibility.eligibleLogicalBytes, 0);
        assert.strictEqual(
          afterEligibility.nextEligibleAtMs,
          youngAt + M.MEMORY_LOG_PRESSURE_RETENTION_MS,
        );
      }).pipe(checkUsage, Effect.provide(live)),
  );
  it.effect(
    "pressure cleanup keeps an unrecovered capacity_exceeded forget sync failure until a retry succeeds",
    () =>
      Effect.gen(function* () {
        yield* TestClock.setTime(fixtureTime);
        yield* seed;
        yield* push();
        const sql = yield* SqlClient.SqlClient;
        const store = yield* Store.MemoryStore;
        const forgottenMemory = M.MemoryId.make(id(79001));
        const forgetOpId = M.MemoryOperationId.make(id(79002));
        const retryOpId = M.MemoryOperationId.make(id(79003));
        const rejectedReceipt = JSON.stringify({
          operationId: forgetOpId,
          memoryId: forgottenMemory,
          operationDigest: "e".repeat(64),
          outcome: "rejected",
          hubSequence: null,
          failureCode: "capacity_exceeded",
          capacity: {
            code: "capacity_exceeded",
            dimension: "permanent_metadata",
            current: 1,
            limit: 1,
            reclaimable: 0,
          },
        });
        yield* sql`INSERT INTO memory_tombstones (space,memory_id,delete_operation_id,deleting_environment_id,deleted_at,suppressed_source_keys_json,suppressed_content_json,source_exclusions_json)
          VALUES (${space},${forgottenMemory},${forgetOpId},${hubEnv},${fixtureTime},'[]','[]','[]')`;
        yield* sql`INSERT INTO memory_outbox (id,space,memory_id,kind,status,metadata_json,next_attempt_at,terminal_at,completed_receipt_json)
          VALUES ('unrecovered-forget-sync',${space},${forgottenMemory},'sync','failed',${JSON.stringify({ kind: "forget", operationId: forgetOpId })},0,${fixtureTime},${rejectedReceipt})`;
        yield* TestClock.adjust(M.MEMORY_LOG_PRESSURE_RETENTION_MS + 1);
        const observed = Store.MemoryStore.of({
          ...store,
          storeBudgetBytes: () =>
            Effect.succeed({ bytes: M.MEMORY_STORE_TARGET_BYTES, basis: "used" as const }),
        });
        const compactor = yield* Compactor.make.pipe(
          Effect.provideService(Store.MemoryStore, observed),
          Effect.provideService(Hub.MemoryHubConfiguration, {
            read: Effect.succeed({ memorySpaceId: space, hubEnvironmentId: hubEnv }),
          }),
        );
        yield* compactor.reclaim(principal());
        assert.lengthOf(
          yield* sql`SELECT 1 FROM memory_outbox WHERE id='unrecovered-forget-sync'`,
          1,
        );
        const now = yield* Clock.currentTimeMillis;
        const heldEligibility = yield* store.transact(store.pressureEligibilityTx(space, now));
        assert.strictEqual(heldEligibility.eligibleLogicalBytes, 0);
        // Once a retry succeeds with a non-rejected forgetRetryOf receipt, the old failure can be pruned.
        const retryReceipt = JSON.stringify({
          operationId: retryOpId,
          memoryId: forgottenMemory,
          operationDigest: "f".repeat(64),
          outcome: "deleted",
          hubSequence: 99,
          forgetRetryOf: { operationId: forgetOpId },
        });
        yield* sql`INSERT INTO memory_events (protocol_version,memory_space_id,memory_id,operation_id,kind,origin_environment_id,operation_digest,metadata_json,receipt_json,created_at)
          VALUES (1,${space},${forgottenMemory},${retryOpId},'forget',${hubEnv},${"f".repeat(64)},'{}',${retryReceipt},${now})`;
        const afterRetryEligibility = yield* store.transact(
          store.pressureEligibilityTx(space, now),
        );
        assert.isAbove(afterRetryEligibility.eligibleLogicalBytes, 0);
        yield* compactor.reclaim(principal());
        assert.lengthOf(
          yield* sql`SELECT 1 FROM memory_outbox WHERE id='unrecovered-forget-sync'`,
          0,
        );
      }).pipe(checkUsage, Effect.provide(live)),
  );
  it.effect(
    "MEMORY_STORE_BUDGET_BYTES is 256 MiB and memory.remember succeeds after pressure reclaim prunes terminal outbox rows",
    () =>
      Effect.gen(function* () {
        assert.strictEqual(M.MEMORY_STORE_BUDGET_BYTES, 268_435_456);
        assert.strictEqual(M.MEMORY_STORE_TARGET_BYTES, 134_217_728);
        yield* TestClock.setTime(fixtureTime);
        yield* seed;
        yield* push();
        const sql = yield* SqlClient.SqlClient;
        const store = yield* Store.MemoryStore;
        const compactor = yield* Compactor.MemoryCompactor;
        const reclaim = yield* Quota.MemoryStoreReclaim;
        const service = yield* Service.MemoryService;
        yield* reclaim.bindHub(
          Option.some({
            memorySpaceId: space,
            reclaim: compactor.reclaim(principal()),
          }),
        );
        yield* sql`INSERT INTO memory_outbox (id,space,memory_id,kind,status,metadata_json,next_attempt_at,terminal_at) VALUES
          ('stale-sync-1',${space},${memoryId},'sync','completed',${JSON.stringify({ operationId: id(88001) })},0,${fixtureTime}),
          ('stale-sync-2',${space},${memoryId},'sync','cancelled',${JSON.stringify({ operationId: id(88002) })},0,${fixtureTime})`;
        yield* TestClock.adjust(M.MEMORY_LOG_PRESSURE_RETENTION_MS + 1);
        // Simulate an over-budget sample whose measured bytes hit the 256 MiB ceiling before reclaim.
        const measuredAt = DateTime.makeUnsafe(yield* Clock.currentTimeMillis);
        yield* store.recordSample(hubEnv, {
          measuredAtUtc: DateTime.formatIso(measuredAt),
          utcDay: DateTime.formatIsoDateUtc(measuredAt),
          status: "partial",
          memoryLogicalBytes: 1024,
          memoryAllocatedBytes: M.MEMORY_STORE_BUDGET_BYTES,
          ftsAllocatedBytes: null,
          dbFileBytes: M.MEMORY_STORE_BUDGET_BYTES + 4096,
          walBytes: null,
          freelistBytes: 0,
          tables: [],
        });
        yield* TestClock.adjust(1000);
        const saved = yield* service.remember(
          { memorySpaceId: space, scope: "user", text: "remembers after outbox pressure cleanup" },
          Effect.void,
        );
        assert.strictEqual(saved.receipt.outcome, "accepted");
        assert.lengthOf(
          yield* sql`SELECT 1 FROM memory_outbox WHERE id IN ('stale-sync-1','stale-sync-2')`,
          0,
        );
      }).pipe(checkUsage, Effect.provide(live)),
  );
});
