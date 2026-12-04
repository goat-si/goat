import { assert, it } from "@effect/vitest";
import { CommandId, EventId, NodeId, ProjectId, RunId, ThreadId } from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import { layerTest, seedParentWithTerminalTask } from "./DelegatedCompletionDelivery.testkit.ts";
import { delegatedTaskRevision } from "./DelegatedTaskRevision.ts";
import * as Queue from "effect/Queue";
import * as Coordinator from "../remoteReports/RemoteDispatchCoordinator.ts";
import {
  answer,
  database,
  makeFixture,
} from "../remoteReports/RemoteDispatchCoordinator.testkit.ts";
import * as EventSink from "./EventSink.ts";
import * as Orchestrator from "./Orchestrator.ts";

it.layer(layerTest)("remote preparation retries", (it) => {
  it.effect(
    "only a newer generation replaces a retryable result, even across acknowledgement and replay",
    () =>
      Effect.gen(function* () {
        const orchestrator = yield* Orchestrator.OrchestratorV2;
        const sink = yield* EventSink.EventSinkV2;
        const threadId = ThreadId.make("origin");
        const runId = RunId.make("parent-run");
        const taskId = NodeId.make("remote-task");
        const now = yield* DateTime.now;
        yield* seedParentWithTerminalTask({
          threadId,
          runId,
          taskId,
          now,
          remote: true,
          rootNodeId: NodeId.make("root"),
          projectId: ProjectId.make("project"),
          deliveryState: "pending",
        });
        const read = orchestrator
          .getThreadProjection(threadId)
          .pipe(Effect.map((p) => p.subagents.find((t) => t.id === taskId)!));
        const seed = yield* read;
        yield* sink.write({
          events: [
            {
              id: EventId.make("start-remote-task"),
              type: "subagent.updated",
              threadId,
              runId,
              nodeId: taskId,
              occurredAt: now,
              payload: {
                ...seed,
                remote: { ...seed.remote!, threadId: null },
                status: "running",
                result: null,
                completedAt: null,
              },
            },
          ],
        });
        const result = (generation: number, status: "failed" | "completed", key: string) =>
          orchestrator.dispatch({
            type: "delegated_task.remote.result",
            parentThreadId: threadId,
            taskId,
            correlationId: seed.remote!.correlationId,
            commandId: CommandId.make(key),
            status,
            preparation: { generation, retryableFailure: status === "failed" },
            summary: key,
          });
        yield* Effect.gen(function* () {
          const fixture = yield* makeFixture(true, {
            dispatch: (command) => orchestrator.dispatch(command),
            getThreadRecords: orchestrator.getThreadRecords,
          });
          yield* Effect.gen(function* () {
            const coordinator = yield* Coordinator.RemoteDispatchCoordinator;
            const launched = yield* coordinator.launch(
              {
                kind: "task",
                originThreadId: threadId,
                task: { taskId, parentRunId: runId },
                delivery: "wake",
                correlationId: seed.remote!.correlationId,
                launch: {
                  host: "box",
                  cwd: "/fixture",
                  workspace: { type: "cwd" },
                  title: "worktree retry",
                  message: "work",
                  runtimeMode: "full-access",
                  callerRuntimeMode: "full-access",
                },
              },
              Effect.void,
            );
            const deliver = (generation: number, status: "failed" | "completed", summary: string) =>
              Effect.gen(function* () {
                const wait = yield* Queue.take(fixture.calls);
                assert.equal(wait.call.host, "box");
                const reply = answer([], status);
                yield* Queue.offer(
                  wait.reply,
                  Effect.succeed({
                    ...reply,
                    observedRun: {
                      ...reply.observedRun!,
                      summary,
                      preparation: { generation, retryableFailure: status === "failed" },
                    },
                  }),
                );
                yield* Queue.take(fixture.commits);
              });
            yield* deliver(0, "failed", "first preparation failure");
            assert.equal((yield* read).result, "first preparation failure");
            assert.equal((yield* coordinator.get(launched.correlationId))?.state, "running");
            yield* deliver(0, "failed", "first preparation failure");
            yield* deliver(1, "failed", "worktree setup failed again");
            const failed = yield* read;
            assert.equal(failed.status, "failed");
            const acknowledge = (key: string) =>
              orchestrator.dispatch({
                type: "delegated_task.completion-delivery.acknowledge",
                commandId: CommandId.make(key),
                parentThreadId: threadId,
                taskId,
                observedByRunId: runId,
                expectedRevision: delegatedTaskRevision(threadId, [], failed),
              });
            yield* acknowledge("read failure");
            assert.equal((yield* read).completionDelivery?.state, "acknowledged");
            assert.isEmpty((yield* result(0, "failed", "older failure")).storedEvents);
            yield* deliver(2, "completed", "retry succeeded");
            assert.equal((yield* coordinator.get(launched.correlationId))?.state, "settled");
            assert.equal((yield* read).completionDelivery?.state, "pending");
            yield* acknowledge("late read of the old failure");
            assert.equal((yield* read).completionDelivery?.state, "pending");
            yield* result(
              2,
              "completed",
              `remote-task-result:${launched.correlationId}:preparation:2`,
            );
            assert.isEmpty((yield* result(2, "completed", "repeated success")).storedEvents);
            assert.isEmpty((yield* result(1, "failed", "late failure")).storedEvents);
            const winner = yield* read;
            assert.equal(winner.status, "completed");
            assert.equal(winner.result, "retry succeeded");
          }).pipe(Effect.provide(fixture.layer));
        }).pipe(Effect.provide(database));
      }),
  );
});
