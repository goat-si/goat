import { assert, it } from "@effect/vitest";
import { ProjectId, ProviderInstanceId, RunId, type OrchestrationV2Run } from "@goat/contracts";
import * as Sqlite from "@goat/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as SqlClient from "effect/sql/SqlClient";
import * as TestClock from "effect/testing/TestClock";
import { AutomationHold } from "../automationHold.ts";
import { idleThreadProjection, liveThreadShell } from "../mcp/McpToolAccess.testkit.ts";
import { ThreadLaunchService } from "../orchestration-v2/ThreadLaunchService.ts";
import { ThreadManagementThreadNotInterruptibleError } from "../orchestration-v2/ThreadManagementErrors.ts";
import { ThreadManagementService } from "../orchestration-v2/ThreadManagementService.ts";
import { runMigrations } from "../persistence/Migrations.ts";
import { ProjectService } from "../project/ProjectService.ts";
import { ProviderRegistry } from "../provider/ProviderRegistryService.ts";
import { ServerSettingsService } from "../serverSettings.ts";
import { makeRoomStore } from "./RoomStore.ts";
import * as Room from "./SuperRoomService.ts";

const project = ProjectId.make("team");
const handle = ProviderInstanceId.make("b");
const provider = { handle, label: "B", modelSelection: { instanceId: handle, model: "test" } };
const runId = RunId.make("run-b");
const db = Sqlite.layer({ filename: ":memory:" });
const fixture = Effect.fnUntraced(function* (recorded: boolean, useStopButton = false) {
  yield* runMigrations();
  const store = yield* makeRoomStore;
  const change = (active: boolean) =>
    store.change(project, { kind: "membership", handle, active }, [provider]);
  yield* change(true);
  yield* store.change(project, { kind: "post", text: "@b work", requestId: "one" }, [provider]);
  const [job] = yield* store.pending;
  yield* store.checked(job!);
  if (recorded) yield* store.sent(job!, runId);
  if (useStopButton) {
    yield* store.change(
      project,
      { kind: "stopHandoff", seq: job!.seq, handle, attempt: job!.attempt },
      [provider],
    );
  } else {
    yield* change(false);
  }
  yield* store.change(
    project,
    { kind: "post", mode: "note", ordered: true, text: "next", requestId: "two" },
    [provider],
  );
  return { store, job: job!, change };
});
type Threads = ThreadManagementService["Service"];
const worker = (
  getThreadRecords: Threads["getThreadRecords"],
  interruptThread: Threads["interruptThread"],
) =>
  Room.layer.pipe(
    Layer.provide(
      Layer.mergeAll(
        Layer.mock(AutomationHold)({ awaitRelease: Effect.void }),
        Layer.mock(ThreadLaunchService)({}),
        Layer.mock(ProjectService)({}),
        Layer.mock(ProviderRegistry)({}),
        Layer.mock(ServerSettingsService)({}),
        Layer.mock(ThreadManagementService)({ getThreadRecords, interruptThread }),
      ),
    ),
  );

it.effect.each(["rejected", "acknowledged", "unresponsive", "defect", "missing run"] as const)(
  "ends a %s stop after five attempts without claiming the provider stopped",
  (behavior) =>
    Effect.gen(function* () {
      const { store, job, change } = yield* fixture(true, behavior === "acknowledged");
      let calls = 0;
      const run = { id: runId, threadId: job.thread, status: "running" } as OrchestrationV2Run;
      const records = { ...idleThreadProjection(liveThreadShell(job.thread)), runs: [run] };
      const clients = worker(
        () => Effect.succeed(behavior === "missing run" ? { ...records, runs: [] } : records),
        Effect.fnUntraced(function* (request) {
          assert.equal(request.runId, runId);
          calls++;
          if (behavior === "defect") return yield* Effect.die(new Error("Provider disconnected"));
          if (behavior === "unresponsive") return yield* Effect.never;
          if (behavior === "rejected")
            return yield* new ThreadManagementThreadNotInterruptibleError({
              threadId: job.thread,
              runId,
            });
          return {
            type: "interrupt_requested" as const,
            run,
            dispatch: { sequence: 1, storedEvents: [] },
          };
        }),
      );
      yield* Effect.gen(function* () {
        yield* Room.SuperRoomService;
        yield* TestClock.adjust(behavior === "unresponsive" ? "3 minutes" : "10 seconds");
        assert.equal(calls, behavior === "missing run" ? 0 : 5);
        const room = (yield* store.read(project))!;
        assert.isFalse(room.turnActive);
        assert.isEmpty(room.outbox);
        const delivery = room.deliveries[0]!;
        assert.equal(delivery.state, "failed");
        assert.equal(
          delivery.detail,
          "Could not confirm that run run-b stopped. It may still be running.",
        );
        // Rejoining, removing again and replaying the stale completion cannot hide the warning or duplicate a live run.
        yield* change(true);
        assert.isFalse((yield* store.read(project))!.deliveries[0]!.retryable);
        assert.isTrue(
          yield* Effect.isFailure(
            store.change(project, { kind: "retry", seq: job.seq, handle }, [provider]),
          ),
        );
        yield* change(false);
        yield* store.finish({ ...job, run: runId }, { text: "late answer", targets: [] }, null, [
          provider,
        ]);
        assert.equal((yield* store.read(project))!.deliveries[0]!.detail, delivery.detail);
        assert.isFalse(
          (yield* store.read(project))!.messages.some((m) => m.text === "late answer"),
        );
      }).pipe(Effect.provide(clients));
    }).pipe(Effect.provide(db)),
);

it.effect.each([false, true])(
  "rechecks a claimed delivery with a missing dispatch id (projection returns: %s)",
  (recovers) =>
    Effect.gen(function* () {
      const { store, job } = yield* fixture(false);
      const sql = yield* SqlClient.SqlClient;
      const messageId = "super:" + job.seq + ":" + handle + ":" + job.attempt;
      const run = { id: runId, threadId: job.thread, status: "running" } as OrchestrationV2Run;
      let calls = 0;
      const clients = worker(
        () =>
          Effect.succeed({
            ...idleThreadProjection(liveThreadShell(job.thread)),
            runs: [{ ...run, status: calls ? ("interrupted" as const) : ("running" as const) }],
          }),
        (request) =>
          Effect.sync(() => {
            assert.equal(request.runId, runId);
            calls++;
            return {
              type: "interrupt_requested" as const,
              run,
              dispatch: { sequence: 1, storedEvents: [] },
            };
          }),
      );
      yield* Effect.gen(function* () {
        yield* Room.SuperRoomService;
        yield* TestClock.adjust("4 seconds");
        assert.isTrue((yield* store.read(project))!.turnActive);
        if (recovers)
          yield* sql`INSERT INTO orchestration_v2_projection_messages(message_id,thread_id,run_id,role,streaming,created_at,updated_at,payload_json)
        VALUES (${messageId},${job.thread},${runId},'user',0,'2026-01-01','2026-01-01','{}')`;
        yield* TestClock.adjust("8 seconds");
        const room = (yield* store.read(project))!;
        assert.isFalse(room.turnActive);
        assert.isEmpty(room.outbox);
        assert.equal(calls, recovers ? 1 : 0);
        assert.equal(room.deliveries[0]!.state, recovers ? "stopped" : "failed");
        assert.equal(
          room.deliveries[0]!.detail,
          recovers
            ? null
            : "Could not confirm whether the member run stopped. It may still be running.",
        );
      }).pipe(Effect.provide(clients));
    }).pipe(Effect.provide(db)),
);
