import {
  CheckpointId,
  CheckpointScopeId,
  CommandId,
  NodeId,
  OrchestrationV2DispatchCommandError,
  ProviderInstanceId,
  RunId,
  ThreadId,
} from "@goat/contracts";
import { Effect } from "effect";
import { describe, expect, it } from "vite-plus/test";
import { dispatchGoat2Command, handoffGoat2Worktree } from "./commandMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import {
  recordGoat2CheckpointTurn,
  recordGoat2Subagent,
  recordGoat2ThreadQueue,
  recordGoat2ThreadSeq,
} from "./threadRegistry.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);
const cid = (id: string) => CommandId.make(id);
const tid = (id: string) => ThreadId.make(id);
const rid = (id: string) => RunId.make(id);

function withWire<A, E>(
  fn: (
    host: ReturnType<typeof makeHostDouble>,
    wire: Effect.Success<ReturnType<typeof makeGoat2Wire>>,
  ) => Effect.Effect<A, E>,
) {
  return Effect.scoped(
    Effect.gen(function* () {
      const host = makeHostDouble({
        command: () => ({ type: "command_result", ok: true }),
      });
      const wire = yield* makeGoat2Wire(host.socket, { newId: (() => { let n = 0; return () => `id-${++n}`; })() });
      yield* wire.hello;
      return yield* fn(host, wire);
    }),
  );
}

describe("extended GOAT 2 command mappings", () => {
  it("maps thread lifecycle, pin, snooze, settle, visit, and metadata commands", async () => {
    const sent = await run(
      withWire((host, wire) =>
        Effect.gen(function* () {
          recordGoat2ThreadSeq(wire, "t-1", 42);
          yield* dispatchGoat2Command(wire, { type: "thread.delete", commandId: cid("c-del"), threadId: tid("t-1") });
          yield* dispatchGoat2Command(wire, {
            type: "thread.settle",
            commandId: cid("c-settle"),
            threadId: tid("t-1"),
            expectedLatestRunId: rid("run-9"),
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.unsettle",
            commandId: cid("c-unsettle"),
            threadId: tid("t-1"),
            reason: "user",
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.auto-settle.set",
            commandId: cid("c-auto"),
            threadId: tid("t-1"),
            enabled: false,
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.snooze",
            commandId: cid("c-snooze"),
            threadId: tid("t-1"),
            snoozedUntil: "2026-12-05T09:00:00.000Z",
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.unsnooze",
            commandId: cid("c-unsnooze"),
            threadId: tid("t-1"),
            reason: "user",
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.pin",
            commandId: cid("c-pin"),
            threadId: tid("t-1"),
            orderKey: "a0",
          });
          yield* dispatchGoat2Command(wire, { type: "thread.unpin", commandId: cid("c-unpin"), threadId: tid("t-1") });
          yield* dispatchGoat2Command(wire, {
            type: "thread.pin.reorder",
            commandId: cid("c-reorder"),
            threadId: tid("t-1"),
            orderKey: "a1",
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.visit",
            commandId: cid("c-visit"),
            threadId: tid("t-1"),
            visitedAt: "2026-12-01T12:00:00.000Z",
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.metadata.update",
            commandId: cid("c-rename"),
            threadId: tid("t-1"),
            title: "Renamed",
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.metadata.update",
            commandId: cid("c-regen"),
            threadId: tid("t-1"),
            regenerateTitle: true,
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.metadata.update",
            commandId: cid("c-ws"),
            threadId: tid("t-1"),
            worktreePath: "/repo/wt-1",
            branch: "feat/a",
            expectedBranch: "main",
          });
          return host.sent;
        }),
      ),
    );

    expect(sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ type: "delete_thread", threadId: "t-1", clientRequestId: "c-del" }),
        expect.objectContaining({
          type: "settle_thread",
          threadId: "t-1",
          expectedLatestRunId: "run-9",
          clientRequestId: "c-settle",
        }),
        expect.objectContaining({ type: "unsettle_thread", threadId: "t-1", clientRequestId: "c-unsettle" }),
        expect.objectContaining({ type: "set_auto_settle", threadId: "t-1", enabled: false }),
        expect.objectContaining({ type: "snooze_thread", threadId: "t-1", snoozedUntil: "2026-12-05T09:00:00.000Z" }),
        expect.objectContaining({ type: "unsnooze_thread", threadId: "t-1" }),
        expect.objectContaining({ type: "pin_thread", threadId: "t-1", orderKey: "a0" }),
        expect.objectContaining({ type: "unpin_thread", threadId: "t-1" }),
        expect.objectContaining({ type: "reorder_pinned_thread", threadId: "t-1", orderKey: "a1" }),
        expect.objectContaining({ type: "mark_read", threadId: "t-1", seq: 42 }),
        expect.objectContaining({ type: "rename_thread", threadId: "t-1", title: "Renamed" }),
        expect.objectContaining({ type: "regenerate_thread_title", threadId: "t-1" }),
        expect.objectContaining({
          type: "change_thread_workspace",
          threadId: "t-1",
          workspaceStrategy: { type: "existing_worktree", worktreePath: "/repo/wt-1", branch: "feat/a" },
          expectedBranch: "main",
        }),
      ]),
    );
  });

  it("maps change_thread, queue controls, retry, subagent stop, checkpoint rollback, merge_back, and worktree handoff", async () => {
    const sent = await run(
      withWire((host, wire) =>
        Effect.gen(function* () {
          recordGoat2ThreadQueue(wire, "t-2", ["q-1", "q-2", "q-3"]);
          recordGoat2CheckpointTurn(wire, "t-2", "cp-turn-2", 2);
          recordGoat2Subagent(wire, "t-2", {
            subagentId: "sub-native",
            origin: "provider_native",
            driver: "codex",
            childThreadId: null,
            runId: "run-4",
          });
          recordGoat2Subagent(wire, "t-2", {
            subagentId: "sub-child",
            origin: "app_owned",
            driver: "codex",
            childThreadId: "t-child",
            runId: "run-5",
          });

          yield* dispatchGoat2Command(wire, {
            type: "thread.runtime-mode.set",
            commandId: cid("c-rm"),
            threadId: tid("t-2"),
            runtimeMode: "approval-required",
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.model-selection.set",
            commandId: cid("c-ms"),
            threadId: tid("t-2"),
            modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
          });
          yield* dispatchGoat2Command(wire, {
            type: "provider.switch",
            commandId: cid("c-sw"),
            threadId: tid("t-2"),
            modelSelection: { instanceId: ProviderInstanceId.make("claudeAgent"), model: "sonnet" },
          });
          yield* dispatchGoat2Command(wire, {
            type: "prepared-run.retry",
            commandId: cid("c-retry"),
            threadId: tid("t-2"),
            runId: rid("run-1"),
            skipSetup: true,
          });
          yield* dispatchGoat2Command(wire, {
            type: "prepared-run.retry",
            commandId: cid("c-retry-ordinary"),
            threadId: tid("t-ordinary"),
            runId: rid("run-ordinary"),
          });
          yield* dispatchGoat2Command(wire, { type: "queue.resume", commandId: cid("c-res"), threadId: tid("t-2") });
          yield* dispatchGoat2Command(wire, {
            type: "subagent.stop",
            commandId: cid("c-stop-native"),
            threadId: tid("t-2"),
            runId: rid("run-4"),
            subagentId: NodeId.make("sub-native"),
          });
          yield* dispatchGoat2Command(wire, {
            type: "subagent.stop",
            commandId: cid("c-stop-child"),
            threadId: tid("t-2"),
            runId: rid("run-5"),
            subagentId: NodeId.make("sub-child"),
          });
          yield* dispatchGoat2Command(wire, {
            type: "queued-run.edit",
            commandId: cid("c-qedit"),
            threadId: tid("t-2"),
            runId: rid("q-1"),
            text: "updated text",
          });
          yield* dispatchGoat2Command(wire, {
            type: "queued-run.cancel",
            commandId: cid("c-qcancel"),
            threadId: tid("t-2"),
            runId: rid("q-2"),
          });
          yield* dispatchGoat2Command(wire, {
            type: "queued-run.reorder",
            commandId: cid("c-qreorder"),
            threadId: tid("t-2"),
            runId: rid("q-3"),
            beforeRunId: rid("q-1"),
          });
          yield* dispatchGoat2Command(wire, {
            type: "queued-message.promote-to-steer",
            commandId: cid("c-qsteer"),
            threadId: tid("t-2"),
            queuedRunId: rid("q-1"),
            targetRunId: rid("run-active"),
          });
          yield* dispatchGoat2Command(wire, {
            type: "checkpoint.rollback",
            commandId: cid("c-cp"),
            threadId: tid("t-2"),
            scopeId: CheckpointScopeId.make("scope-1"),
            checkpointId: CheckpointId.make("cp-turn-2"),
            restoreFiles: true,
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.merge_back",
            commandId: cid("c-merge"),
            createdBy: "user",
            creationSource: "mobile",
            sourceThreadId: tid("t-fork"),
            targetThreadId: tid("t-main"),
            sourcePoint: { type: "run", runId: rid("run-7") },
          });
          yield* handoffGoat2Worktree(wire, {
            threadId: "t-2",
            branch: "feat/handoff",
            baseRef: "main",
            startFromOrigin: true,
            clientRequestId: "c-wt-handoff",
          });
          return host.sent;
        }),
      ),
    );

    expect(sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ type: "change_thread", threadId: "t-2", runtimeMode: "approval-required" }),
        expect.objectContaining({
          type: "change_thread",
          threadId: "t-2",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
        }),
        expect.objectContaining({
          type: "change_thread",
          threadId: "t-2",
          modelSelection: { instanceId: "claudeAgent", model: "sonnet" },
        }),
        expect.objectContaining({ type: "retry_thread", threadId: "t-2", skipSetup: true, expectedRunId: "run-1" }),
        expect.objectContaining({ type: "retry_thread", threadId: "t-ordinary" }),
        expect.objectContaining({ type: "resume_queue", threadId: "t-2" }),
        expect.objectContaining({
          type: "stop_agents",
          threadId: "t-2",
          targets: [{ kind: "native", driver: "codex", subagentId: "sub-native", expectedRunId: "run-4" }],
        }),
        expect.objectContaining({
          type: "stop_agents",
          threadId: "t-2",
          targets: [{ kind: "thread", threadId: "t-child", expectedRunId: "run-5" }],
        }),
        expect.objectContaining({ type: "edit_queued", threadId: "t-2", inputId: "q-1", text: "updated text" }),
        expect.objectContaining({ type: "cancel_queued", threadId: "t-2", inputId: "q-2" }),
        expect.objectContaining({ type: "reorder_queued", threadId: "t-2", inputIds: ["q-3", "q-1", "q-2"] }),
        expect.objectContaining({ type: "promote_to_steer", threadId: "t-2", inputId: "q-1" }),
        expect.objectContaining({ type: "revert_checkpoint", threadId: "t-2", turn: 2, restoreFiles: true }),
        expect.objectContaining({ type: "merge_back", threadId: "t-fork", targetThreadId: "t-main", runId: "run-7" }),
        expect.objectContaining({
          type: "handoff_worktree",
          threadId: "t-2",
          branch: "feat/handoff",
          baseRef: "main",
          startFromOrigin: true,
        }),
      ]),
    );
    const ordinaryRetry = sent.find((frame) => frame.type === "retry_thread" && frame.threadId === "t-ordinary");
    expect(ordinaryRetry).not.toHaveProperty("expectedRunId");
  });

  it("fails closed on checkpoint.rollback when turn is not in threadRegistry and handles unknown visit seq and title+branch updates", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: () => ({ type: "command_result", ok: true }),
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;

          const rollbackErr = yield* Effect.flip(
            dispatchGoat2Command(wire, {
              type: "checkpoint.rollback",
              commandId: cid("c-cp-unknown"),
              threadId: tid("t-unknown"),
              scopeId: CheckpointScopeId.make("scope-1"),
              checkpointId: CheckpointId.make("cp-turn-99"),
              restoreFiles: true,
            }),
          );

          yield* dispatchGoat2Command(wire, {
            type: "thread.visit",
            commandId: cid("c-visit-unknown"),
            threadId: tid("t-unknown"),
            visitedAt: "2026-12-01T12:00:00.000Z",
          });

          yield* dispatchGoat2Command(wire, {
            type: "thread.metadata.update",
            commandId: cid("c-meta-both"),
            threadId: tid("t-unknown"),
            title: "Renamed",
            branch: "feat/new",
          });

          return { rollbackErr, sent: host.sent };
        }),
      ),
    );

    expect(result.rollbackErr).toMatchObject({
      commandType: "checkpoint.rollback",
      message: expect.stringContaining("Checkpoint turn is unknown"),
    });
    expect(result.sent.some((f) => f.type === "revert_checkpoint")).toBe(false);
    expect(result.sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          type: "mark_read",
          threadId: "t-unknown",
          seq: Number.MAX_SAFE_INTEGER,
        }),
        expect.objectContaining({ type: "rename_thread", threadId: "t-unknown", title: "Renamed" }),
        expect.objectContaining({
          type: "change_thread_workspace",
          threadId: "t-unknown",
          workspaceStrategy: { type: "root", branch: "feat/new" },
        }),
      ]),
    );
  });

  it("maps thread.pull-request.watch locally and routes remotely only when host_status confirms threadPrTracking and remoteThreadCommands", async () => {
    const unknownCap = await run(
      withWire((host, wire) =>
        Effect.gen(function* () {
          // Before host_status arrives, wire.threadPrTracking() is null -> must fail closed with zero frames sent.
          const err = yield* Effect.flip(
            dispatchGoat2Command(wire, {
              type: "thread.pull-request.watch",
              commandId: cid("c-pr-watch-unknown-cap"),
              threadId: tid("t-local"),
              host: "github.com",
              repository: "acme/app",
              number: 42,
              watching: true,
            }),
          );
          return { err, sent: host.sent };
        }),
      ),
    );
    expect(unknownCap.sent.some((f) => f.type === "watch_thread_pull_request")).toBe(false);
    expect((unknownCap.err as OrchestrationV2DispatchCommandError).detail).toBe("unsupported");

    const localSent = await run(
      withWire((host, wire) =>
        Effect.gen(function* () {
          host.push({ type: "host_status", subId: "sub-hs", threadPrTracking: true });
          yield* dispatchGoat2Command(wire, {
            type: "thread.pull-request.watch",
            commandId: cid("c-pr-watch-local"),
            threadId: tid("t-local"),
            host: "github.com",
            repository: "acme/app",
            number: 42,
            watching: true,
            link: { url: "https://github.com/acme/app/pull/42", source: "manual" },
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.pull-request.watch",
            commandId: cid("c-pr-unwatch-local"),
            threadId: tid("t-local"),
            host: "github.com",
            repository: "acme/app",
            number: 42,
            watching: false,
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.pull-request.link",
            commandId: cid("c-pr-link-local"),
            threadId: tid("t-local"),
            host: "github.com",
            repository: "acme/app",
            number: 42,
            url: "https://github.com/acme/app/pull/42",
            source: "manual",
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.pull-request.unlink",
            commandId: cid("c-pr-unlink-local"),
            threadId: tid("t-local"),
            host: "github.com",
            repository: "acme/app",
            number: 42,
          });
          return host.sent;
        }),
      ),
    );
    expect(localSent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          type: "watch_thread_pull_request",
          threadId: "t-local",
          pullRequest: { host: "github.com", repository: "acme/app", number: 42 },
          watching: true,
        }),
        expect.objectContaining({
          type: "watch_thread_pull_request",
          threadId: "t-local",
          pullRequest: { host: "github.com", repository: "acme/app", number: 42 },
          watching: false,
        }),
        expect.objectContaining({
          type: "link_thread_pull_request",
          threadId: "t-local",
          pullRequest: { host: "github.com", repository: "acme/app", number: 42 },
          url: "https://github.com/acme/app/pull/42",
        }),
        expect.objectContaining({
          type: "unlink_thread_pull_request",
          threadId: "t-local",
          pullRequest: { host: "github.com", repository: "acme/app", number: 42 },
        }),
      ]),
    );

    const remoteId = tid("goat2-remote:peer-1:thread-pr-1");
    const watchRemote = {
      type: "thread.pull-request.watch" as const,
      commandId: cid("c-pr-watch-remote"),
      threadId: remoteId,
      host: "github.com",
      repository: "acme/app",
      number: 77,
      watching: true,
    };

    const older = await run(
      withWire((host, wire) =>
        Effect.gen(function* () {
          host.push({ type: "host_status", subId: "sub-hs" });
          const err = yield* Effect.flip(dispatchGoat2Command(wire, watchRemote));
          return { err, sent: host.sent };
        }),
      ),
    );
    expect(older.sent.some((f) => f.type === "watch_thread_pull_request")).toBe(false);
    expect((older.err as OrchestrationV2DispatchCommandError).detail).toBe("unsupported");

    const olderNoPrTracking = await run(
      withWire((host, wire) =>
        Effect.gen(function* () {
          host.push({ type: "host_status", subId: "sub-hs", remoteThreadCommands: true });
          const err = yield* Effect.flip(dispatchGoat2Command(wire, watchRemote));
          return { err, sent: host.sent };
        }),
      ),
    );
    expect(olderNoPrTracking.sent.some((f) => f.type === "watch_thread_pull_request")).toBe(false);
    expect((olderNoPrTracking.err as OrchestrationV2DispatchCommandError).detail).toBe("unsupported");

    const forwarded = await run(
      withWire((host, wire) =>
        Effect.gen(function* () {
          host.push({ type: "host_status", subId: "sub-hs", remoteThreadCommands: true, threadPrTracking: true });
          yield* dispatchGoat2Command(wire, watchRemote);
          return host.sent;
        }),
      ),
    );
    expect(forwarded.find((f) => f.type === "watch_thread_pull_request")).toMatchObject({
      type: "watch_thread_pull_request",
      threadId: "thread-pr-1",
      machine: { nodeId: "peer-1" },
      pullRequest: { host: "github.com", repository: "acme/app", number: 77 },
      watching: true,
    });
  });
});
