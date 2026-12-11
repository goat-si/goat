import {
  CommandId,
  EnvironmentId,
  NodeId,
  ORCHESTRATION_V2_WS_METHODS,
  RunId,
  ThreadId,
} from "@goat2/contracts";
import type { ChildReported, ChildStarted, LogLine, ThreadCard } from "@goat2/contracts-rs";
import { describe, expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";

import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { createGoat2ShellCursorStore, subscribeGoat2Shell } from "./shellMethod.ts";
import { applyCardChanged, projectShellSnapshot } from "./shellProjection.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { applyThreadEvents, emptyThreadState, projectGoat2Thread } from "./threadProjection.ts";
import { getGoat2ChildCards } from "./threadRegistry.ts";
import { makeGoat2Wire } from "./wire.ts";

const T1 = "2026-12-03T10:00:00.000Z";
const T2 = "2026-12-03T10:01:00.000Z";
const T3 = "2026-12-03T10:02:00.000Z";

function makeCard(id: string, overrides: Partial<ThreadCard> = {}): ThreadCard {
  return {
    id,
    kind: "human",
    title: id,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5.4" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { total: 0, running: 0, needsYou: 0 },
    followUpMode: "steer",
    archivedAt: null,
    updatedAt: T1,
    epoch: "epoch-1",
    appliedSeq: 1,
    cardSeq: 1,
    ...overrides,
  };
}

function makePrepared(): PreparedConnection {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen-1",
    nodeId: NodeId.make("node-1"),
    noisePub: "pub",
    relays: [],
    phoneKeyRef: "ref",
  });
  return {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
}

function childStartedLine(seq: number, at: string, payload: ChildStarted): LogLine {
  return {
    v: 1,
    seq,
    at,
    type: "child.started",
    ...payload,
  };
}

function childReportedLine(seq: number, at: string, payload: ChildReported): LogLine {
  return {
    v: 1,
    seq,
    at,
    type: "child.reported",
    ...payload,
  };
}

describe("task visibility and per-target stop parity (GOAT 2)", () => {
  it.effect("routes subagent.stop for a queued app_owned child without activeRunId to stop_thread", () =>
    Effect.gen(function* () {
      const parentCard = makeCard("parent-1", {
        status: "idle",
        cardSeq: 1,
      });
      const queuedChildCard = makeCard("child-q", {
        kind: "agent",
        title: "Queued Worker",
        parent: { threadId: "parent-1", byItemId: "mcp:parent-run-1:item-q" },
        status: "queued",
        cardSeq: 2,
      });
      const host = makeHostDouble({
        subscriptions: {
          subscribe_cards: [
            { type: "card_changed", card: parentCard },
            { type: "card_changed", card: queuedChildCard },
            { type: "cards_caught_up", cursor: { epoch: "epoch-1", cardSeq: 2 } },
          ],
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
          subscribe_thread: (frame) => [
            {
              type: "thread_event",
              threadId: frame.threadId,
              line: {
                v: 1,
                seq: 1,
                at: T1,
                type: "thread.created",
                kind: "human",
                title: "Parent",
                projectId: null,
                botId: null,
                parent: null,
                engine: parentCard.engine,
                followUpMode: "steer",
              },
            },
            {
              type: "thread_event",
              threadId: frame.threadId,
              line: {
                v: 1,
                seq: 2,
                at: T1,
                type: "run.started",
                runId: "parent-run-1",
                inputIds: [],
                generation: 1,
                engineRef: null,
              },
            },
            {
              type: "thread_event",
              threadId: frame.threadId,
              line: childStartedLine(3, T1, {
                childThreadId: "child-q",
                task: "Queued work",
                byItemId: "mcp:parent-run-1:item-q",
              }),
            },
            {
              type: "thread_caught_up",
              threadId: frame.threadId,
              cursor: { epoch: "epoch-1", seq: 3 },
              unread: false,
            },
          ],
        },
      });

      return yield* Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;

          const shellFiber = yield* Effect.forkChild(
            session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
              Stream.filter((entry) => entry.kind === "snapshot"),
              Stream.runHead,
            ),
          );
          yield* Effect.yieldNow;
          const snapshot = Option.getOrThrow(yield* Fiber.join(shellFiber));
          expect(snapshot.kind).toBe("snapshot");

          const threadFiber = yield* Effect.forkChild(
            session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
              threadId: ThreadId.make("parent-1"),
            }).pipe(
              Stream.filter((entry) => entry.kind === "snapshot"),
              Stream.runHead,
            ),
          );
          Option.getOrThrow(yield* Fiber.join(threadFiber));

          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "subagent.stop",
            commandId: CommandId.make("cmd-stop-queued"),
            threadId: ThreadId.make("parent-1"),
            runId: RunId.make("parent-run-1"),
            subagentId: NodeId.make("child-q"),
          });

          const stopFrame = host.sent.find(
            (frame) => frame.type === "stop_thread" || frame.type === "stop_agents",
          );
          expect(stopFrame).toMatchObject({
            type: "stop_thread",
            threadId: "child-q",
          });
        }),
      );
    }),
  );

  it.effect("re-records cached local cards on resumingWire so threadRegistry keeps child cards", () =>
    Effect.gen(function* () {
      const parentCard = makeCard("parent-resume", { cardSeq: 1 });
      const childCard = makeCard("child-resume", {
        kind: "agent",
        parent: { threadId: "parent-resume", byItemId: "mcp:run-1:item-r" },
        status: "running",
        activeRunId: "child-run-1",
        cardSeq: 2,
      });
      const cursorStore = createGoat2ShellCursorStore();

      const host1 = makeHostDouble({
        subscriptions: {
          subscribe_cards: [
            { type: "card_changed", card: parentCard },
            { type: "card_changed", card: childCard },
            { type: "cards_caught_up", cursor: { epoch: "epoch-1", cardSeq: 2 } },
          ],
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
        },
      });

      yield* Effect.scoped(
        Effect.gen(function* () {
          const wire1 = yield* makeGoat2Wire(host1.socket);
          const sawSnapshot = yield* Deferred.make<void>();
          const fiber1 = yield* Effect.forkChild(
            subscribeGoat2Shell(wire1, {}, { cursorStore }).pipe(
              Stream.tap((entry) =>
                entry.kind === "snapshot" ? Deferred.succeed(sawSnapshot, undefined) : Effect.void,
              ),
              Stream.runDrain,
            ),
          );
          yield* Deferred.await(sawSnapshot);
          expect(getGoat2ChildCards(wire1, "parent-resume").map((c) => c.id)).toEqual([
            "child-resume",
          ]);
          host1.drop(1006, "network lost");
          yield* Fiber.await(fiber1);
        }),
      );

      const host2 = makeHostDouble({
        subscriptions: {
          subscribe_cards: [
            { type: "cards_caught_up", cursor: { epoch: "epoch-1", cardSeq: 2 } },
          ],
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
        },
      });

      return yield* Effect.scoped(
        Effect.gen(function* () {
          const wire2 = yield* makeGoat2Wire(host2.socket);
          yield* subscribeGoat2Shell(wire2, {}, { cursorStore }).pipe(
            Stream.filter((entry) => entry.kind === "snapshot"),
            Stream.runHead,
          );
          expect(getGoat2ChildCards(wire2, "parent-resume").map((c) => c.id)).toEqual([
            "child-resume",
          ]);
        }),
      );
    }),
  );

  it("excludes remote forwarded child cards from local parent pendingBackgroundTasks", () => {
    const localParent = makeCard("parent-local", { cardSeq: 1 });
    const remoteChild = makeCard("child-remote", {
      machine: { nodeId: "peer-1", name: "Mac Studio" },
      kind: "agent",
      parent: { threadId: "parent-local", byItemId: "mcp:run-1:item-rem" },
      status: "running",
      activeRunId: "remote-run-1",
      cardSeq: 2,
    });
    const localChild = makeCard("child-local", {
      kind: "agent",
      parent: { threadId: "parent-local", byItemId: "mcp:run-1:item-loc" },
      status: "running",
      activeRunId: "local-run-1",
      cardSeq: 3,
    });

    const snapshot = projectShellSnapshot(
      [localParent, remoteChild, localChild],
      [],
      "env-1",
      [],
    );
    const parentShell = snapshot.threads.find((t) => t.id === "parent-local");
    expect(
      parentShell?.pendingBackgroundTasks?.map((t) =>
        t.kind === "subagent" ? t.childThreadId : t.taskId,
      ),
    ).toEqual(["child-local"]);

    const cardEvent = applyCardChanged(localParent, [localParent, remoteChild, localChild], []);
    expect(cardEvent?.kind).toBe("thread.updated");
    if (cardEvent?.kind !== "thread.updated") throw new Error("expected thread.updated");
    expect(
      cardEvent.thread.pendingBackgroundTasks?.map((t) =>
        t.kind === "subagent" ? t.childThreadId : t.taskId,
      ),
    ).toEqual(["child-local"]);
  });

  it("keeps restarted Run 2 child running even when Run 1 card has older latestRunCompletedAt, and prefers newer card failure over earlier wake", () => {
    const parentEngine = makeCard("parent-1").engine;
    const baseState = emptyThreadState("parent-1");

    // Case A: Run 1 settled at T1, Run 2 started via child.started at T2 while Run-1 card is still cached.
    const stateRestarted = applyThreadEvents(baseState, "parent-1", [
      {
        v: 1,
        seq: 1,
        at: T1,
        type: "thread.created",
        kind: "human",
        title: "Parent",
        projectId: null,
        botId: null,
        parent: null,
        engine: parentEngine,
        followUpMode: "steer",
      },
      childStartedLine(2, T2, {
        childThreadId: "child-restarted",
        task: "Run 2 task",
        byItemId: "mcp:parent-run-2:item-restarted",
      }),
    ]);
    const staleRun1Card = makeCard("child-restarted", {
      kind: "agent",
      parent: { threadId: "parent-1", byItemId: "mcp:parent-run-2:item-restarted" },
      status: "idle",
      latestRunCompletedAt: T1,
      latestRunOutcome: "completed",
      updatedAt: T1,
    });
    const projRestarted = projectGoat2Thread(stateRestarted, {
      childCards: [staleRun1Card],
    });
    expect(projRestarted.subagents.find((s) => s.id === "child-restarted")?.status).toBe("running");

    // Case B: Run 1 completed wake at T2, followed by Run 2 failure at T3 on child card before wake lands.
    const stateFailedLater = applyThreadEvents(baseState, "parent-1", [
      {
        v: 1,
        seq: 1,
        at: T1,
        type: "thread.created",
        kind: "human",
        title: "Parent",
        projectId: null,
        botId: null,
        parent: null,
        engine: parentEngine,
        followUpMode: "steer",
      },
      childStartedLine(2, T1, {
        childThreadId: "child-retried",
        task: "Retry task",
        byItemId: "mcp:parent-run-1:item-retry",
      }),
      childReportedLine(3, T2, {
        childThreadId: "child-retried",
        childRunId: "child-run-1",
        status: "completed",
        summary: "Run 1 done",
        childCursor: { epoch: "epoch-1", seq: 4 },
      }),
    ]);
    const failedLaterCard = makeCard("child-retried", {
      kind: "agent",
      parent: { threadId: "parent-1", byItemId: "mcp:parent-run-1:item-retry" },
      status: "failed",
      latestRunCompletedAt: T3,
      latestRunOutcome: "failed",
      updatedAt: T3,
    });
    const projFailedLater = projectGoat2Thread(stateFailedLater, {
      childCards: [failedLaterCard],
    });
    expect(projFailedLater.subagents.find((s) => s.id === "child-retried")?.status).toBe("failed");
  });

  it("stops an idle parent's async child via fenced stop_agents on parent thread.stop and propagates per-target failure", async () => {
    const parentCard = makeCard("parent-idle", { status: "idle" });
    const asyncChildCard = makeCard("child-async-1", {
      kind: "worker",
      title: "Async worker",
      parent: { threadId: "parent-idle", byItemId: "mcp:r1:task.create:async1" },
      status: "running",
      activeRunId: "child-run-async-1",
      updatedAt: T2,
    });
    let failChildStop = true;
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: parentCard },
          { type: "card_changed", card: asyncChildCard },
          { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 2 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      command: (frame) => {
        if (frame.type === "stop_thread") {
          return { type: "command_result", ok: true, value: { threadId: frame.threadId } };
        }
        if (frame.type === "stop_agents") {
          const status = failChildStop ? ("not_running" as const) : ("stopped" as const);
          failChildStop = false;
          return {
            type: "command_result",
            ok: true,
            value: {
              stopAgents: frame.targets.map((target) => ({
                target,
                status,
                runId: target.expectedRunId,
              })),
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          // Hydrate shell cards into the wire registry (idle parent + running async child).
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
            Stream.filter((item) => item.kind === "snapshot"),
            Stream.runHead,
            Effect.map(Option.getOrThrow),
          );

          // 1. First stop on idle parent: emits stop_thread(parent) + fenced stop_agents(child)
          //    and surfaces the per-target failure directly.
          const firstExit = yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.stop",
            commandId: CommandId.make("cmd-stop-idle-parent-1"),
            threadId: ThreadId.make("parent-idle"),
          }).pipe(Effect.exit);
          expect(firstExit._tag).toBe("Failure");
          if (firstExit._tag === "Failure") {
            expect(String(firstExit.cause)).toContain("Async worker (run changed or not running)");
          }

          // 2. Second stop on idle parent succeeds once stop_agents returns stopped.
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.stop",
            commandId: CommandId.make("cmd-stop-idle-parent-2"),
            threadId: ThreadId.make("parent-idle"),
          });

          const stopAgentsFrames = host.sent.filter((f) => f.type === "stop_agents");
          expect(stopAgentsFrames).toHaveLength(2);
          expect(stopAgentsFrames[0]).toMatchObject({
            type: "stop_agents",
            threadId: "parent-idle",
            targets: [
              {
                kind: "thread",
                threadId: "child-async-1",
                expectedRunId: "child-run-async-1",
              },
            ],
          });
        }),
      ),
    );
  });

  it("resolves missing-card child activeRunId authoritatively in subscribe_thread-only mode for parent thread.stop and subagent.stop", async () => {
    const parentLines: Array<LogLine> = [
      {
        v: 1,
        seq: 1,
        at: T1,
        type: "thread.created",
        kind: "human",
        title: "Parent thread",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/workspace",
        },
        followUpMode: "steer",
      },
      {
        v: 1,
        seq: 2,
        at: T1,
        type: "run.started",
        runId: "parent-run-1",
        inputIds: [],
        generation: 1,
        engineRef: null,
      },
      childStartedLine(3, T1, {
        childThreadId: "child-no-card",
        task: "Audit without card cache",
        byItemId: "mcp:parent-run-1:task.create:1",
      }),
      {
        v: 1,
        seq: 4,
        at: T2,
        type: "run.finished",
        runId: "parent-run-1",
        outcome: "completed",
      },
    ];
    const childLines: Array<LogLine> = [
      {
        v: 1,
        seq: 1,
        at: T1,
        type: "thread.created",
        kind: "worker",
        title: "Missing-card worker",
        projectId: "proj-1",
        botId: null,
        parent: { threadId: "parent-thread-only", byItemId: "mcp:parent-run-1:task.create:1" },
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/workspace",
        },
        followUpMode: "steer",
      },
      {
        v: 1,
        seq: 2,
        at: T1,
        type: "run.started",
        runId: "child-run-real-9",
        inputIds: [],
        generation: 1,
        engineRef: null,
      },
    ];
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: (frame) => {
          if (frame.type !== "subscribe_thread") return [];
          if (frame.threadId === "parent-thread-only") {
            return [
              ...parentLines.map((line) => ({
                type: "thread_event" as const,
                threadId: "parent-thread-only",
                line,
              })),
              {
                type: "thread_caught_up" as const,
                threadId: "parent-thread-only",
                cursor: { epoch: "ep-1", seq: 4 },
              },
            ];
          }
          if (frame.threadId === "child-no-card") {
            return [
              ...childLines.map((line) => ({
                type: "thread_event" as const,
                threadId: "child-no-card",
                line,
              })),
              {
                type: "thread_caught_up" as const,
                threadId: "child-no-card",
                cursor: { epoch: "ep-1", seq: 2 },
              },
            ];
          }
          return [];
        },
      },
      command: (frame) => {
        if (frame.type === "stop_thread") {
          return { type: "command_result", ok: true, value: { threadId: frame.threadId } };
        }
        if (frame.type === "stop_agents") {
          return {
            type: "command_result",
            ok: true,
            value: {
              stopAgents: frame.targets.map((target) => ({
                target,
                status: "stopped" as const,
                runId: target.expectedRunId,
              })),
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          // Subscribe ONLY to the parent thread (NO subscribe_cards / subscribeShell!).
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
            threadId: ThreadId.make("parent-thread-only"),
          }).pipe(
            Stream.filter((item) => item.kind === "snapshot"),
            Stream.runHead,
            Effect.map(Option.getOrThrow),
          );

          // 1. Parent thread.stop must query child-no-card authoritatively and fence on child-run-real-9 (NOT parent-run-1!).
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.stop",
            commandId: CommandId.make("cmd-stop-thread-only"),
            threadId: ThreadId.make("parent-thread-only"),
          });

          // 2. Direct subagent.stop in subscribe_thread-only mode also fences on child-run-real-9.
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "subagent.stop",
            commandId: CommandId.make("cmd-subagent-stop-thread-only"),
            threadId: ThreadId.make("parent-thread-only"),
            runId: RunId.make("parent-run-1"),
            subagentId: NodeId.make("child-no-card"),
          });

          const stopAgentsFrames = host.sent.filter((f) => f.type === "stop_agents");
          expect(stopAgentsFrames).toHaveLength(2);
          for (const frame of stopAgentsFrames) {
            expect(frame).toMatchObject({
              type: "stop_agents",
              threadId: "parent-thread-only",
              targets: [
                {
                  kind: "thread",
                  threadId: "child-no-card",
                  expectedRunId: "child-run-real-9",
                },
              ],
            });
          }
        }),
      ),
    );
  });

  it("parses checkpoint fold queuedInputs/activeRunId and handles thread_missing reset promptly in subscribe_thread-only mode", async () => {
    const parentLines: Array<LogLine> = [
      {
        v: 1,
        seq: 1,
        at: T1,
        type: "thread.created",
        kind: "human",
        title: "Parent checkpoint test",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/workspace",
        },
        followUpMode: "steer",
      },
      childStartedLine(2, T1, {
        childThreadId: "child-ckpt-queued",
        task: "Queued child behind checkpoint",
        byItemId: "mcp:p-run:task.create:q1",
      }),
      childStartedLine(3, T1, {
        childThreadId: "child-gone",
        task: "Deleted child",
        byItemId: "mcp:p-run:task.create:g1",
      }),
    ];
    const ckptCard = makeCard("child-ckpt-queued", {
      kind: "worker",
      title: "Checkpoint queued worker",
      parent: { threadId: "parent-ckpt", byItemId: "mcp:p-run:task.create:q1" },
      status: "queued",
    });
    const ckptLine: LogLine = {
      v: 1,
      seq: 40,
      at: T2,
      type: "checkpoint",
      card: ckptCard,
      fold: {
        activeRunId: null,
        activeRunInputIds: [],
        activeRunReachedEngine: false,
        queuedInputs: [
          {
            inputId: "in-ckpt-1",
            text: "queued behind checkpoint",
            mode: "followup",
            source: { kind: "user" },
          },
        ],
        pendingSteers: [],
        steeredInputs: [],
        heldInputs: [],
        openRequests: [],
        runningChildIds: [],
        lastRunOutcome: null,
        counters: { inputs: 1, runs: 1, items: 2 },
        nativeAgents: [],
      },
    };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: (frame) => {
          if (frame.type !== "subscribe_thread") return [];
          if (frame.threadId === "parent-ckpt") {
            return [
              ...parentLines.map((line) => ({
                type: "thread_event" as const,
                threadId: "parent-ckpt",
                line,
              })),
              {
                type: "thread_caught_up" as const,
                threadId: "parent-ckpt",
                cursor: { epoch: "ep-1", seq: 3 },
              },
            ];
          }
          if (frame.threadId === "child-ckpt-queued") {
            // Non-compact replay starting at a checkpoint: NO input.accepted, NO card/fold on caught_up.
            return [
              { type: "thread_event" as const, threadId: "child-ckpt-queued", line: ckptLine },
              {
                type: "thread_caught_up" as const,
                threadId: "child-ckpt-queued",
                cursor: { epoch: "ep-1", seq: 40 },
              },
            ];
          }
          if (frame.threadId === "child-gone") {
            // Real host emits thread_reset(reason: "thread_missing") and never sends thread_caught_up.
            return [
              {
                type: "thread_reset" as const,
                threadId: "child-gone",
                reason: "thread_missing" as const,
                epoch: "ep-1",
              },
            ];
          }
          return [];
        },
      },
      command: (frame) => {
        if (frame.type === "stop_thread") {
          return { type: "command_result", ok: true, value: { threadId: frame.threadId } };
        }
        return { type: "command_result", ok: true };
      },
    });

    const startedAt = Date.now();
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
            threadId: ThreadId.make("parent-ckpt"),
          }).pipe(
            Stream.filter((item) => item.kind === "snapshot"),
            Stream.runHead,
            Effect.map(Option.getOrThrow),
          );

          // 1. Parent thread.stop discovers checkpoint queued input on child-ckpt-queued and
          //    handles child-gone's thread_missing reset immediately without hitting 5s timeout.
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.stop",
            commandId: CommandId.make("cmd-stop-parent-ckpt"),
            threadId: ThreadId.make("parent-ckpt"),
          });

          // 2. Direct subagent.stop also detects the checkpoint-queued child and holds its queue.
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "subagent.stop",
            commandId: CommandId.make("cmd-subagent-stop-ckpt"),
            threadId: ThreadId.make("parent-ckpt"),
            runId: RunId.make("p-run"),
            subagentId: NodeId.make("child-ckpt-queued"),
          });

          const stopThreadIds = host.sent
            .filter((f): f is Extract<typeof f, { type: "stop_thread" }> => f.type === "stop_thread")
            .map((f) => f.threadId);
          expect(stopThreadIds).toEqual(["parent-ckpt", "child-ckpt-queued", "child-ckpt-queued"]);
        }),
      ),
    );
    // discipline-allow: test-wall-clock lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
    expect(Date.now() - startedAt).toBeLessThan(2000);
  });

  it("keeps queued input after input.changed startsRun=false in missing-card replay for both parent and direct stop", async () => {
    const parentLines: Array<LogLine> = [
      {
        v: 1,
        seq: 1,
        at: T1,
        type: "thread.created",
        kind: "human",
        title: "Parent startsRun withdrawal test",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/workspace",
        },
        followUpMode: "steer",
      },
      childStartedLine(2, T1, {
        childThreadId: "child-withdrawn-start",
        task: "Queued child whose start admission was withdrawn",
        byItemId: "mcp:p-run:task.create:w1",
      }),
    ];
    const childLines: Array<LogLine> = [
      {
        v: 1,
        seq: 1,
        at: T1,
        type: "thread.created",
        kind: "worker",
        title: "Withdrawn start worker",
        projectId: "proj-1",
        botId: null,
        parent: { threadId: "parent-withdrawn", byItemId: "mcp:p-run:task.create:w1" },
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/workspace",
        },
        followUpMode: "steer",
      },
      {
        v: 1,
        seq: 2,
        at: T1,
        type: "input.accepted",
        inputId: "in-w1",
        clientRequestId: "cr-w1",
        text: "still queued after startsRun=false",
        mode: "followup",
        from: { kind: "user" },
        startsRun: true,
      },
      {
        v: 1,
        seq: 3,
        at: T2,
        type: "input.changed",
        inputId: "in-w1",
        startsRun: false,
      },
    ];
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: (frame) => {
          if (frame.type !== "subscribe_thread") return [];
          if (frame.threadId === "parent-withdrawn") {
            return [
              ...parentLines.map((line) => ({
                type: "thread_event" as const,
                threadId: "parent-withdrawn",
                line,
              })),
              {
                type: "thread_caught_up" as const,
                threadId: "parent-withdrawn",
                cursor: { epoch: "ep-1", seq: 2 },
              },
            ];
          }
          if (frame.threadId === "child-withdrawn-start") {
            return [
              ...childLines.map((line) => ({
                type: "thread_event" as const,
                threadId: "child-withdrawn-start",
                line,
              })),
              {
                type: "thread_caught_up" as const,
                threadId: "child-withdrawn-start",
                cursor: { epoch: "ep-1", seq: 3 },
              },
            ];
          }
          return [];
        },
      },
      command: (frame) => {
        if (frame.type === "stop_thread") {
          return { type: "command_result", ok: true, value: { threadId: frame.threadId } };
        }
        return { type: "command_result", ok: true };
      },
    });

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
            threadId: ThreadId.make("parent-withdrawn"),
          }).pipe(
            Stream.filter((item) => item.kind === "snapshot"),
            Stream.runHead,
            Effect.map(Option.getOrThrow),
          );

          // 1. Parent stop must still discover and hold child-withdrawn-start.
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.stop",
            commandId: CommandId.make("cmd-stop-parent-withdrawn"),
            threadId: ThreadId.make("parent-withdrawn"),
          });

          // 2. Direct subagent.stop must also stop/hold child-withdrawn-start (not fail not_running).
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "subagent.stop",
            commandId: CommandId.make("cmd-stop-subagent-withdrawn"),
            threadId: ThreadId.make("parent-withdrawn"),
            runId: RunId.make("p-run"),
            subagentId: NodeId.make("child-withdrawn-start"),
          });

          const stopThreadIds = host.sent
            .filter((f): f is Extract<typeof f, { type: "stop_thread" }> => f.type === "stop_thread")
            .map((f) => f.threadId);
          expect(stopThreadIds).toEqual([
            "parent-withdrawn",
            "child-withdrawn-start",
            "child-withdrawn-start",
          ]);
        }),
      ),
    );
  });
});
