import { beforeEach, describe, expect, it } from "@effect/vitest";
import {
  CommandId,
  EnvironmentId,
  NodeId,
  ORCHESTRATION_V2_WS_METHODS,
  RunId,
  ThreadId,
  type OrchestrationV2ShellStreamItem,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2ThreadStreamItem,
} from "@goat2/contracts";
import type { DecisionItem, LogLine, NativeAgentSummary, ThreadCard, TurnItem } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import { pendingSubagentRequestsByThread, subagentRequest } from "../state/threadShell.ts";
import { deriveThreadTurnSubagents, resolveSubagentPillSegment } from "../state/threadSubagents.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { clearDefaultGoat2ShellCursorStoreForTests } from "./shellMethod.ts";
import { projectShellSnapshot } from "./shellProjection.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import {
  clearDefaultGoat2ThreadCursorStoreForTests,
  getGoat2ThreadProjection,
  loadEarlierGoat2ThreadHistory,
  subscribeGoat2Thread,
} from "./threadMethod.ts";
import { makeGoat2Wire } from "./wire.ts";
import {
  applyItemStarted,
  applyThreadCaughtUp,
  applyThreadEvents,
  emptyThreadState,
  projectGoat2Thread,
} from "./threadProjection.ts";

const AT1 = "2026-12-01T10:00:00.000Z";
const AT2 = "2026-12-01T10:00:05.000Z";
const AT3 = "2026-12-01T10:00:10.000Z";
const AT4 = "2026-12-01T10:00:20.000Z";

const makeLine = <T extends LogLine["type"]>(
  seq: number,
  body: Extract<LogLine, { type: T }>,
): LogLine => ({ ...body, v: 1, seq, at: body.at ?? AT1 });

const makeCard = (id: string, overrides: Partial<ThreadCard> = {}): ThreadCard => ({
  id,
  kind: "human",
  title: id,
  projectId: "proj-1",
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
  updatedAt: AT1,
  epoch: "ep-1",
  appliedSeq: 1,
  cardSeq: 1,
  ...overrides,
});

const makeCreatedLine = (id: string, seq = 1): LogLine =>
  makeLine(seq, {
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
      cwd: "/repo",
    },
    followUpMode: "steer",
    v: 1,
    seq,
    at: AT1,
  });

const makeConnection = (): PreparedConnection => ({
  environmentId: EnvironmentId.make("machine"),
  label: "MacBook",
  httpBaseUrl: "http://127.0.0.1",
  socketUrl: "ws://127.0.0.1/ws",
  httpAuthorization: null,
  target: new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "MacBook",
    connectionId: "conn-1",
    nodeId: "node-1",
    noisePub: "pub-1",
    relays: [],
    phoneKeyRef: "phone-key-1",
  }),
});

describe("GOAT 2 mobile subagent & task projection and control", () => {
  // Each test is a fresh process: a shell subscribe resumes from the cards the default cursor store holds.
  beforeEach(() => {
    clearDefaultGoat2ShellCursorStoreForTests();
  });

  it("projects child.started/child.reported into grouped app_owned subagent items, projection.subagents, and quiet wake notices", () => {
    const childCard1 = makeCard("child-1", {
      kind: "worker",
      title: "Audit API routes",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:thread.start:c1" },
      engine: {
        providerInstanceId: "claude-team",
        modelSelection: { instanceId: "claude-team", model: "claude-sonnet-4-6" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      status: "idle",
      latestRunOutcome: "completed",
      latestAnswerExcerpt: "All routes checked.",
      updatedAt: AT3,
    });
    const childCard2 = makeCard("child-2", {
      kind: "worker",
      title: "Fix mobile layout",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:thread.start:c2" },
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5.4" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      status: "running",
      activeRunId: "child-run-2",
      activeRunStartedAt: AT2,
      updatedAt: AT3,
    });

    const lines: LogLine[] = [
      makeCreatedLine("parent-1", 1),
      makeLine(2, {
        type: "input.accepted",
        inputId: "in-1",
        clientRequestId: "cr-1",
        from: { kind: "user" },
        mode: "steer",
        text: "Run two tasks",
        attachments: [],
        v: 1,
        seq: 2,
        at: AT1,
      }),
      makeLine(3, {
        type: "run.started",
        runId: "run-1",
        generation: 1,
        engineRef: null,
        inputIds: ["in-1"],
        v: 1,
        seq: 3,
        at: AT1,
      }),
      makeLine(4, {
        type: "child.started",
        childThreadId: "child-1",
        task: "Inspect API routes for auth gaps",
        byItemId: "mcp:run-1:thread.start:c1",
        v: 1,
        seq: 4,
        at: AT1,
      }),
      makeLine(5, {
        type: "child.started",
        childThreadId: "child-2",
        task: "Fix mobile layout overflow",
        byItemId: "mcp:run-1:thread.start:c2",
        v: 1,
        seq: 5,
        at: AT2,
      }),
      makeLine(6, {
        type: "child.reported",
        childThreadId: "child-1",
        childRunId: "child-run-1",
        status: "completed",
        summary: "All routes checked.",
        childCursor: { epoch: "ep-1", seq: 4 },
        v: 1,
        seq: 6,
        at: AT3,
      }),
      makeLine(7, {
        type: "input.accepted",
        inputId: "in-wake-1",
        clientRequestId: "wake-1",
        from: { kind: "child", threadId: "child-1" },
        mode: "followup",
        text: '[child thread child-1 "Audit API routes" finished: completed]\nAll routes checked.',
        attachments: [],
        v: 1,
        seq: 7,
        at: AT3,
      }),
    ];

    const state = applyThreadEvents(emptyThreadState("parent-1"), "parent-1", lines);
    const projection = projectGoat2Thread(state, {
      childCards: [childCard1, childCard2],
      resolveProviderDriver: (id) => (id === "claude-team" ? "claudeAgent" : id),
    });

    const subagentItems = projection.turnItems.filter((item) => item.type === "subagent");
    expect(subagentItems).toHaveLength(2);
    expect(subagentItems[0]).toMatchObject({
      type: "subagent",
      origin: "app_owned",
      subagentId: "child-1",
      childThreadId: "child-1",
      title: "Audit API routes",
      status: "completed",
      driver: "claudeAgent",
      providerInstanceId: "claude-team",
      result: "All routes checked.",
      runId: "run-1",
    });
    expect(subagentItems[1]).toMatchObject({
      type: "subagent",
      origin: "app_owned",
      subagentId: "child-2",
      childThreadId: "child-2",
      title: "Fix mobile layout",
      status: "running",
      driver: "codex",
      providerInstanceId: "codex",
      runId: "run-1",
    });

    expect(projection.subagents).toHaveLength(2);
    const turnSubagents = deriveThreadTurnSubagents(projection);
    expect(turnSubagents).not.toBeNull();
    expect(turnSubagents?.liveCount).toBe(1);
    expect(turnSubagents?.settledCount).toBe(1);
    expect(resolveSubagentPillSegment(turnSubagents)?.label).toBe("1/2");

    // Child-completion wake becomes a quiet delegated_task notification, not a user_message bubble.
    const wakeNotice = projection.turnItems.find((item) => item.type === "notification");
    expect(wakeNotice).toMatchObject({
      type: "notification",
      outcome: "completed",
      source: { kind: "delegated_task", childThreadId: "child-1" },
    });
    expect(
      projection.messages.some(
        (m) => m.role === "user" && m.text.includes("[child thread child-1"),
      ),
    ).toBe(false);
  });

  it("projects provider_native subagents from thread_caught_up.nativeAgents and live item_started", () => {
    const caughtUpNative: NativeAgentSummary = {
      driver: "claudeAgent",
      subagentId: "native-1",
      itemId: "item-native-1",
      firstItemId: "item-native-1",
      runId: "run-1",
      status: "completed",
      title: "Codebase researcher",
      task: "Search usages",
      model: "claude-haiku-4-5",
      firstSeq: 3,
      lastSeq: 3,
      firstAt: AT1,
      lastAt: AT2,
    };
    const runningNativeItem: TurnItem = {
      id: "item-native-2",
      threadId: "parent-1",
      runId: "run-1",
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 5,
      status: "running",
      title: "Test verifier",
      startedAt: AT2,
      completedAt: null,
      updatedAt: AT3,
      type: "subagent",
      subagentId: "native-2",
      origin: "provider_native",
      driver: "claudeAgent",
      providerInstanceId: "claudeAgent",
      childThreadId: null,
      prompt: "Run targeted tests",
      progress: "Running vitest",
      result: null,
    };

    let state = applyThreadEvents(emptyThreadState("parent-1"), "parent-1", [
      makeCreatedLine("parent-1", 1),
      makeLine(2, {
        type: "run.started",
        runId: "run-1",
        generation: 1,
        engineRef: null,
        inputIds: [],
        v: 1,
        seq: 2,
        at: AT1,
      }),
    ]);
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s1",
      threadId: "parent-1",
      cursor: { epoch: "ep-1", seq: 3 },
      nativeAgents: [caughtUpNative],
      nativeAgentsTruncated: 0,
      nativeAgentsFrom: 1,
    });
    state = applyItemStarted(state, {
      type: "item_started",
      subId: "s1",
      threadId: "parent-1",
      item: runningNativeItem,
    });

    const projection = projectGoat2Thread(state);
    expect(projection.subagents.map((a) => a.id)).toEqual(["native-1", "native-2"]);
    const liveNative = projection.subagents.find((a) => a.id === "native-2");
    expect(liveNative).toMatchObject({
      origin: "provider_native",
      driver: "claudeAgent",
      status: "running",
      progress: "Running vitest",
      nativeTaskRef: { driver: "claudeAgent", nativeId: "native-2", strength: "strong" },
    });
    expect(resolveSubagentPillSegment(deriveThreadTurnSubagents(projection))?.label).toBe("1/2");
  });

  it("populates parent pendingBackgroundTasks from active child cards and exposes child approval requests", () => {
    const parent = makeCard("parent-1", { status: "idle" });
    const runningChild = makeCard("child-run", {
      kind: "worker",
      title: "Background researcher",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:thread.start:1" },
      status: "running",
      activeRunId: "c-run-1",
      activeRunStartedAt: AT2,
      updatedAt: AT2,
    });
    const approvalChild = makeCard("child-approve", {
      kind: "worker",
      title: "Migration runner",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:thread.start:2" },
      status: "needs_you",
      activeRunId: "c-run-2",
      needsYou: { kind: "approval", summary: "Run db migrate" },
      needsYouAt: AT3,
      updatedAt: AT3,
    });
    const inbox: DecisionItem[] = [
      {
        status: "open",
        dock: { threadId: "child-approve", requestId: "req-child-1" },
        createdAt: AT3,
      } as unknown as DecisionItem,
    ];

    const snap = projectShellSnapshot([parent, runningChild, approvalChild], [], "env-1", inbox);
    const parentShell = snap.threads.find((t) => t.id === "parent-1");
    expect(parentShell?.pendingBackgroundTasks).toEqual([
      expect.objectContaining({
        taskId: "child-run",
        kind: "subagent",
        childThreadId: "child-run",
        description: "Background researcher",
      }),
      expect.objectContaining({
        taskId: "child-approve",
        kind: "subagent",
        childThreadId: "child-approve",
        description: "Migration runner",
      }),
    ]);

    // While the parent itself has an active run, pendingBackgroundTasks stays empty (matches GOAT 1).
    const activeParentSnap = projectShellSnapshot(
      [{ ...parent, status: "running", activeRunId: "parent-run-1" }, runningChild, approvalChild],
      [],
      "env-1",
      inbox,
    );
    expect(activeParentSnap.threads.find((t) => t.id === "parent-1")?.pendingBackgroundTasks).toEqual([]);

    // When the parent is waiting on user input (needs_you), pending active children stay visible.
    const waitingParentSnap = projectShellSnapshot(
      [{ ...parent, status: "needs_you", activeRunId: "parent-run-1" }, runningChild, approvalChild],
      [],
      "env-1",
      inbox,
    );
    expect(waitingParentSnap.threads.find((t) => t.id === "parent-1")?.pendingBackgroundTasks).toHaveLength(2);

    const childApproveShell = snap.threads.find((t) => t.id === "child-approve")!;
    expect(subagentRequest(childApproveShell)).toBe("approval");
    expect(pendingSubagentRequestsByThread(snap.threads).get(ThreadId.make("parent-1"))).toBe(
      "approval",
    );
  });

  it("supports getThreadProjection, live child-card refresh, and subagent.stop using child activeRunId", async () => {
    const parentCard = makeCard("parent-1", { status: "running", activeRunId: "parent-run-1" });
    const childCard = makeCard("child-2", {
      kind: "worker",
      title: "Worker Two",
      parent: { threadId: "parent-1", byItemId: "mcp:parent-run-1:thread.start:c2" },
      status: "running",
      activeRunId: "child-run-9",
      activeRunStartedAt: AT2,
      updatedAt: AT2,
    });
    const nativeItem: TurnItem = {
      id: "item-n1",
      threadId: "parent-1",
      runId: "parent-run-1",
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 4,
      status: "running",
      title: "Native researcher",
      startedAt: AT2,
      completedAt: null,
      updatedAt: AT2,
      type: "subagent",
      subagentId: "native-1",
      origin: "provider_native",
      driver: "claudeAgent",
      providerInstanceId: "claudeAgent",
      childThreadId: null,
      prompt: "Search",
      result: null,
    };

    let cardsSubId = "";
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: (frame) => {
          cardsSubId = frame.subId;
          return [
            { type: "card_changed", card: parentCard },
            { type: "card_changed", card: childCard },
            { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 2 } },
          ];
        },
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
        subscribe_thread: [
          { type: "thread_event", threadId: "parent-1", line: makeCreatedLine("parent-1", 1) },
          {
            type: "thread_event",
            threadId: "parent-1",
            line: makeLine(2, {
              type: "run.started",
              runId: "parent-run-1",
              generation: 1,
              engineRef: null,
              inputIds: [],
              v: 1,
              seq: 2,
              at: AT1,
            }),
          },
          {
            type: "thread_event",
            threadId: "parent-1",
            line: makeLine(3, {
              type: "child.started",
              childThreadId: "child-2",
              task: "Do work",
              byItemId: "mcp:parent-run-1:thread.start:c2",
              v: 1,
              seq: 3,
              at: AT2,
            }),
          },
          {
            type: "thread_caught_up",
            threadId: "parent-1",
            cursor: { epoch: "ep-1", seq: 3 },
            nativeAgents: [],
            nativeAgentsTruncated: 0,
            nativeAgentsFrom: 1,
          },
          { type: "item_started", threadId: "parent-1", item: nativeItem },
        ],
      },
      command: (frame) =>
        frame.type === "stop_agents"
          ? { type: "command_result", ok: true, value: { stopAgents: [] } }
          : { type: "command_result", ok: true },
    });

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(makeConnection(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;

          const shellQueue = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
          const shellFiber = yield* Stream.runForEach(
            session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}),
            (item) => Queue.offer(shellQueue, item).pipe(Effect.asVoid),
          ).pipe(Effect.forkScoped);

          // Wait for shell snapshot so child cards are recorded in registry.
          let sawShellSync = false;
          while (!sawShellSync) {
            const item = yield* Queue.take(shellQueue);
            if (item.kind === "synchronized") sawShellSync = true;
          }

          const threadQueue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const threadFiber = yield* Stream.runForEach(
            session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({
              threadId: ThreadId.make("parent-1"),
            }),
            (item) => Queue.offer(threadQueue, item).pipe(Effect.asVoid),
          ).pipe(Effect.forkScoped);

          let latestProjection: OrchestrationV2ThreadProjection | null = null;
          // Consume initial snapshot, synchronized, and live item_started snapshot.
          for (let i = 0; i < 3; i += 1) {
            const item = yield* Queue.take(threadQueue);
            if (item.kind === "snapshot") latestProjection = item.projection;
          }
          expect(latestProjection?.subagents.map((s) => s.id)).toEqual(["child-2", "native-1"]);

          // getThreadProjection must be registered on GOAT 2 sessions (required by interruptThreadTurn).
          const fetched = yield* session.client[ORCHESTRATION_V2_WS_METHODS.getThreadProjection]({
            threadId: ThreadId.make("parent-1"),
          });
          expect(fetched.subagents.map((s) => s.id)).toEqual(["child-2", "native-1"]);

          // Stopping the app-owned child sends stop_agents with the CHILD's activeRunId, not parent-run-1.
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "subagent.stop",
            commandId: CommandId.make("cmd-stop-child"),
            threadId: ThreadId.make("parent-1"),
            runId: RunId.make("parent-run-1"),
            subagentId: NodeId.make("child-2"),
          });
          // Stopping the live provider-native subagent sends stop_agents with kind: "native".
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "subagent.stop",
            commandId: CommandId.make("cmd-stop-native"),
            threadId: ThreadId.make("parent-1"),
            runId: RunId.make("parent-run-1"),
            subagentId: NodeId.make("native-1"),
          });

          const stopFrames = host.sent.filter((f) => f.type === "stop_agents");
          expect(stopFrames).toEqual([
            expect.objectContaining({
              type: "stop_agents",
              threadId: "parent-1",
              targets: [
                { kind: "thread", threadId: "child-2", expectedRunId: "child-run-9" },
              ],
            }),
            expect.objectContaining({
              type: "stop_agents",
              threadId: "parent-1",
              targets: [
                {
                  kind: "native",
                  driver: "claudeAgent",
                  subagentId: "native-1",
                  expectedRunId: "parent-run-1",
                },
              ],
            }),
          ]);

          // When the child card finishes later, parent thread emits an updated snapshot automatically.
          host.push({
            type: "card_changed",
            subId: cardsSubId,
            card: {
              ...childCard,
              cardSeq: 3,
              status: "idle",
              activeRunId: null,
              latestRunOutcome: "completed",
              latestAnswerExcerpt: "Finished worker two",
              updatedAt: AT4,
            },
          });
          const updatedItem = yield* Queue.take(threadQueue);
          expect(updatedItem.kind).toBe("snapshot");
          if (updatedItem.kind === "snapshot") {
            expect(updatedItem.projection.subagents.find((s) => s.id === "child-2")?.status).toBe(
              "completed",
            );
          }

          yield* Fiber.interrupt(threadFiber);
          yield* Fiber.interrupt(shellFiber);
        }),
      ),
    );
  });

  it("thread.stop on an idle parent also stops active running and queued background children", async () => {
    const parentCard = makeCard("parent-1", { status: "idle" });
    const runningChild = makeCard("child-run", {
      kind: "worker",
      title: "Running child",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:task.create:1" },
      status: "running",
      activeRunId: "c-run-1",
      activeRunStartedAt: AT2,
      updatedAt: AT2,
    });
    const queuedChild = makeCard("child-queued", {
      kind: "worker",
      title: "Queued child",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:task.create:2" },
      status: "queued",
      updatedAt: AT2,
    });
    const doneChild = makeCard("child-done", {
      kind: "worker",
      title: "Done child",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:task.create:3" },
      status: "idle",
      updatedAt: AT2,
    });

    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: parentCard },
          { type: "card_changed", card: runningChild },
          { type: "card_changed", card: queuedChild },
          { type: "card_changed", card: doneChild },
          { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 4 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      command: (frame) =>
        frame.type === "stop_agents"
          ? {
              type: "command_result",
              ok: true,
              value: {
                stopAgents: frame.targets.map((target) => ({
                  target,
                  status: "stopping" as const,
                  runId: target.expectedRunId,
                })),
              },
            }
          : { type: "command_result", ok: true },
    });

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(makeConnection(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;

          const shellQueue = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
          const shellFiber = yield* Stream.runForEach(
            session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}),
            (item) => Queue.offer(shellQueue, item).pipe(Effect.asVoid),
          ).pipe(Effect.forkScoped);

          let sawShellSync = false;
          while (!sawShellSync) {
            const item = yield* Queue.take(shellQueue);
            if (item.kind === "synchronized") sawShellSync = true;
          }

          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.stop",
            commandId: CommandId.make("cmd-stop-bg"),
            threadId: ThreadId.make("parent-1"),
          });

          expect(host.sent.filter((f) => f.type === "stop_thread" || f.type === "stop_agents")).toEqual([
            expect.objectContaining({ type: "stop_thread", threadId: "parent-1" }),
            expect.objectContaining({
              type: "stop_agents",
              threadId: "parent-1",
              targets: [{ kind: "thread", threadId: "child-run", expectedRunId: "c-run-1" }],
            }),
            expect.objectContaining({ type: "stop_thread", threadId: "child-queued" }),
          ]);

          yield* Fiber.interrupt(shellFiber);
        }),
      ),
    );
  });

  it("keeps non-wake child messages before child.reported as user_message while turning post-report wakes into notifications", () => {
    const childCard = makeCard("child-1", {
      kind: "worker",
      title: "Research lane",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:task.create:1" },
      status: "idle",
      latestRunOutcome: "completed",
      updatedAt: AT4,
    });
    const echoedOriginReport: TurnItem = {
      id: "um-origin-report",
      threadId: "parent-1",
      runId: "run-2",
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 1,
      status: "completed",
      title: null,
      startedAt: AT2,
      completedAt: AT2,
      updatedAt: AT2,
      type: "user_message",
      createdBy: "agent",
      creationSource: "mcp",
      messageId: "in-origin-report",
      senderThreadId: "child-1",
      inputIntent: "turn_start",
      text: "Progress update from child via origin.report",
      attachments: [],
    };
    const lines: LogLine[] = [
      makeCreatedLine("parent-1", 1),
      makeLine(2, {
        type: "child.started",
        childThreadId: "child-1",
        task: "Check protocol",
        byItemId: "mcp:run-1:task.create:1",
        v: 1,
        seq: 2,
        at: AT1,
      }),
      makeLine(3, {
        type: "input.accepted",
        inputId: "in-origin-report",
        clientRequestId: "cr-origin-1",
        from: { kind: "child", threadId: "child-1" },
        mode: "followup",
        text: "Progress update from child via origin.report",
        attachments: [],
        v: 1,
        seq: 3,
        at: AT2,
      }),
      makeLine(4, {
        type: "run.started",
        runId: "run-2",
        generation: 1,
        engineRef: null,
        inputIds: ["in-origin-report"],
        v: 1,
        seq: 4,
        at: AT2,
      }),
      makeLine(5, {
        type: "item.completed",
        runId: "run-2",
        engineLocator: null,
        item: echoedOriginReport,
        v: 1,
        seq: 5,
        at: AT2,
      }),
      makeLine(6, {
        type: "child.reported",
        childThreadId: "child-1",
        childRunId: "child-run-1",
        status: "completed",
        summary: "Protocol verified",
        childCursor: { epoch: "ep-1", seq: 8 },
        v: 1,
        seq: 6,
        at: AT3,
      }),
      makeLine(7, {
        type: "input.accepted",
        inputId: "in-wake-1",
        clientRequestId: "cr-wake-1",
        from: { kind: "child", threadId: "child-1" },
        mode: "followup",
        text: '[child thread child-1 "Research lane" finished: completed]\nProtocol verified',
        attachments: [],
        v: 1,
        seq: 7,
        at: AT3,
      }),
    ];

    const state = applyThreadEvents(emptyThreadState("parent-1"), "parent-1", lines);
    const projection = projectGoat2Thread(state, { childCards: [childCard] });

    expect(
      projection.messages.some(
        (m) => m.role === "user" && m.text === "Progress update from child via origin.report",
      ),
    ).toBe(true);
    const notifications = projection.turnItems.filter((i) => i.type === "notification");
    expect(notifications).toHaveLength(1);
    expect(notifications[0]).toMatchObject({
      type: "notification",
      outcome: "completed",
      source: { kind: "delegated_task", childThreadId: "child-1" },
    });
  });

  it("surfaces per-target stop_agents errors for subagent.stop", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [{ type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 0 } }],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      command: (frame) =>
        frame.type === "stop_agents"
          ? {
              type: "command_result",
              ok: true,
              value: {
                stopAgents: frame.targets.map((target) => ({
                  target,
                  status: "unsupported" as const,
                })),
              },
            }
          : { type: "command_result", ok: true },
    });

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(makeConnection(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;

          const err = yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "subagent.stop",
            commandId: CommandId.make("cmd-stop-unsupported"),
            threadId: ThreadId.make("parent-1"),
            runId: RunId.make("run-1"),
            subagentId: NodeId.make("native-1"),
          }).pipe(Effect.flip);

          expect(err).toMatchObject({
            _tag: "OrchestrationV2DispatchCommandError",
            detail: "unsupported",
          });
        }),
      ),
    );
  });

  it("ephemeral getThreadProjection fallback does not overwrite a non-live main thread controller", async () => {
    clearDefaultGoat2ThreadCursorStoreForTests();
    let subscribeCalls = 0;
    let firstSubId = "";
    const recentInput = makeLine(10, {
      type: "input.accepted",
      inputId: "in-10",
      clientRequestId: "cr-10",
      from: { kind: "user" },
      mode: "steer",
      text: "Latest prompt",
      attachments: [],
      v: 1,
      seq: 10,
      at: AT2,
    });
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: (frame) => {
          subscribeCalls += 1;
          if (subscribeCalls === 1) {
            firstSubId = frame.subId;
            // Hold the main subscription in non-live replay state (no thread_caught_up yet).
            return [{ type: "thread_event", threadId: "parent-1", line: recentInput }];
          }
          // Second (ephemeral) subscription catches up immediately.
          return [
            { type: "thread_event", threadId: "parent-1", line: makeCreatedLine("parent-1", 1) },
            {
              type: "thread_caught_up",
              threadId: "parent-1",
              cursor: { epoch: "ep-1", seq: 1 },
              nativeAgents: [],
              nativeAgentsTruncated: 0,
              nativeAgentsFrom: 1,
            },
          ];
        },
      },
      read: (frame) =>
        frame.type === "read_page"
          ? {
              type: "page",
              reqId: frame.reqId,
              threadId: "parent-1",
              lines: [makeCreatedLine("parent-1", 1)],
              hasMore: false,
            }
          : undefined,
    });

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;

          const threadQueue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const threadFiber = yield* Stream.runForEach(
            subscribeGoat2Thread(wire, {
              threadId: ThreadId.make("parent-1"),
              acceptBoundedSnapshot: true,
            }),
            (item) => Queue.offer(threadQueue, item).pipe(Effect.asVoid),
          ).pipe(Effect.forkScoped);

          // Wait briefly until first subscribe_thread frame is sent.
          while (!firstSubId) {
            yield* Effect.yieldNow;
          }

          // One-shot fallback while main subscription is not live yet.
          const fetched = yield* getGoat2ThreadProjection(wire, {
            threadId: ThreadId.make("parent-1"),
          });
          expect(fetched.thread.id).toBe("parent-1");

          // Main subscription now catches up; its controller must still be registered for loadEarlier and fast-path reads.
          host.push({
            type: "thread_caught_up",
            subId: firstSubId,
            threadId: "parent-1",
            cursor: { epoch: "ep-1", seq: 10 },
            nativeAgents: [],
            nativeAgentsTruncated: 0,
            nativeAgentsFrom: 1,
          });
          const firstItem = yield* Queue.take(threadQueue);
          expect(firstItem.kind).toBe("snapshot");

          const fastPath = yield* getGoat2ThreadProjection(wire, {
            threadId: ThreadId.make("parent-1"),
          });
          expect(fastPath.thread.id).toBe("parent-1");
          expect(subscribeCalls).toBe(2);

          const earlier = yield* loadEarlierGoat2ThreadHistory(wire, {
            threadId: ThreadId.make("parent-1"),
          });
          expect(earlier).toEqual({ _tag: "loaded" });

          yield* Fiber.interrupt(threadFiber);
        }),
      ),
    );
  });

  it("preserves child.reported across duplicate/older replayed child.started, updates runId on re-start, and aligns with settled child cards", () => {
    const baseState = emptyThreadState("parent-1");
    const start1 = makeLine(2, {
      type: "child.started",
      v: 1,
      seq: 2,
      at: AT1,
      childThreadId: "child-1",
      byItemId: "mcp:run-1:task.create:1",
      task: "Initial task",
    });
    const report1 = makeLine(4, {
      type: "child.reported",
      v: 1,
      seq: 4,
      at: AT2,
      childThreadId: "child-1",
      childRunId: "c-run-1",
      childCursor: { epoch: "ep-1", seq: 4 },
      status: "completed",
      summary: "Done cleanly",
    });
    const start2 = makeLine(6, {
      type: "child.started",
      v: 1,
      seq: 6,
      at: AT3,
      childThreadId: "child-1",
      byItemId: "mcp:run-2:task.create:2",
      task: "Second pass",
    });

    // Case 1: duplicate/older replayed child.started (seq 2) after child.reported (seq 4) must not reset status.
    const proj1 = projectGoat2Thread({
      ...baseState,
      lines: [makeCreatedLine("parent-1", 1), start1, report1, start1],
    });
    expect(proj1.subagents).toHaveLength(1);
    expect(proj1.subagents[0]).toMatchObject({
      childThreadId: "child-1",
      status: "completed",
      result: "Done cleanly",
    });

    // Case 2: genuinely newer child.started (seq 6 in run-2) updates runId to run-2.
    const proj2 = projectGoat2Thread(
      { ...baseState, lines: [makeCreatedLine("parent-1", 1), start1, report1, start2] },
      {
        childCards: [
          makeCard("child-1", {
            parent: { threadId: "parent-1", byItemId: "mcp:run-2:task.create:2" },
            status: "running",
            activeRunId: "c-run-2",
            updatedAt: AT3,
          }),
        ],
      },
    );
    expect(proj2.subagents[0]).toMatchObject({
      childThreadId: "child-1",
      runId: "run-2",
      status: "running",
    });

    // Case 3: child card already settled idle (no active run, no child.reported line) aligns to completed instead of stuck running.
    const projSettled = projectGoat2Thread(
      { ...baseState, lines: [makeCreatedLine("parent-1", 1), start1] },
      {
        childCards: [
          makeCard("child-1", {
            parent: { threadId: "parent-1", byItemId: "mcp:run-1:task.create:1" },
            status: "idle",
            latestRunCompletedAt: AT2,
            updatedAt: AT2,
          }),
        ],
      },
    );
    expect(projSettled.subagents[0]?.status).toBe("completed");
  });

  it("surfaces per-target stop_agents errors when thread.stop fails on one of multiple active children", async () => {
    const parentCard = makeCard("parent-1", { status: "idle" });
    const childA = makeCard("child-a", {
      kind: "worker",
      title: "Worker A",
      parent: { threadId: "parent-1", byItemId: "mcp:r1:task.create:a" },
      status: "running",
      activeRunId: "run-a",
      updatedAt: AT2,
    });
    const childB = makeCard("child-b", {
      kind: "worker",
      title: "Worker B",
      parent: { threadId: "parent-1", byItemId: "mcp:r1:task.create:b" },
      status: "running",
      activeRunId: "run-b",
      updatedAt: AT2,
    });

    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: parentCard },
          { type: "card_changed", card: childA },
          { type: "card_changed", card: childB },
          { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 3 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      command: (frame) => {
        if (frame.type === "stop_thread") return { type: "command_result", ok: true };
        if (frame.type === "stop_agents") {
          return {
            type: "command_result",
            ok: true,
            value: {
              stopAgents: frame.targets.map((target) => ({
                target,
                status:
                  target.kind === "thread" && target.threadId === "child-b"
                    ? ("failed" as const)
                    : ("stopped" as const),
                runId: target.expectedRunId,
              })),
            },
          };
        }
        return undefined;
      },
    });

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(makeConnection(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          const shellQueue = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
          const shellFiber = yield* Stream.runForEach(
            session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}),
            (item) => Queue.offer(shellQueue, item).pipe(Effect.asVoid),
          ).pipe(Effect.forkScoped);
          let sawShellSync = false;
          while (!sawShellSync) {
            const item = yield* Queue.take(shellQueue);
            if (item.kind === "synchronized") sawShellSync = true;
          }
          const err = yield* Effect.flip(
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "thread.stop",
              commandId: CommandId.make("cmd-stop-partial"),
              threadId: ThreadId.make("parent-1"),
            }),
          );
          expect(String(err.message)).toContain("Stopped 1");
          expect(String(err.message)).toContain("Worker B (failed)");
          yield* Fiber.interrupt(shellFiber);
        }),
      ),
    );
  });

  it("surfaces not_running on thread targets as needing attention instead of reporting success", async () => {
    const parentCard = makeCard("parent-1", { status: "idle" });
    const childA = makeCard("child-a", {
      kind: "worker",
      title: "Worker A",
      parent: { threadId: "parent-1", byItemId: "mcp:r1:task.create:a" },
      status: "running",
      activeRunId: "run-a-old",
      updatedAt: AT2,
    });

    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: parentCard },
          { type: "card_changed", card: childA },
          { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 2 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      command: (frame) => {
        if (frame.type === "stop_thread") return { type: "command_result", ok: true };
        if (frame.type === "stop_agents") {
          return {
            type: "command_result",
            ok: true,
            value: {
              stopAgents: frame.targets.map((target) => ({
                target,
                status: "not_running" as const,
                runId: target.expectedRunId,
              })),
            },
          };
        }
        return undefined;
      },
    });

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(makeConnection(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          const shellQueue = yield* Queue.unbounded<OrchestrationV2ShellStreamItem>();
          const shellFiber = yield* Stream.runForEach(
            session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}),
            (item) => Queue.offer(shellQueue, item).pipe(Effect.asVoid),
          ).pipe(Effect.forkScoped);
          let sawShellSync = false;
          while (!sawShellSync) {
            const item = yield* Queue.take(shellQueue);
            if (item.kind === "synchronized") sawShellSync = true;
          }

          const threadStopErr = yield* Effect.flip(
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "thread.stop",
              commandId: CommandId.make("cmd-stop-stale-run"),
              threadId: ThreadId.make("parent-1"),
            }),
          );
          expect(String(threadStopErr.message)).toContain("Worker A");
          expect(String(threadStopErr.message)).toContain("run changed or not running");

          const subagentStopErr = yield* Effect.flip(
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "subagent.stop",
              commandId: CommandId.make("cmd-subagent-stale-run"),
              threadId: ThreadId.make("parent-1"),
              runId: RunId.make("parent-run-1"),
              subagentId: NodeId.make("child-a"),
            }),
          );
          expect(String(subagentStopErr.message)).toContain("Child run changed or is no longer running");
          yield* Fiber.interrupt(shellFiber);
        }),
      ),
    );
  });
});
