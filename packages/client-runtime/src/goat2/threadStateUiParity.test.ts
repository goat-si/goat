import { describe, expect, it } from "@effect/vitest";
import {
  CommandId,
  ProviderInstanceId,
  RunId,
  RuntimeRequestId,
  ThreadId,
  type OrchestrationV2ThreadStreamItem,
} from "@goat2/contracts";
import type { DecisionItem, LogLine, NativeAgentSummary, ThreadCard } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import { applyOrchestrationV2ProjectionEvent } from "../state/orchestrationV2Projection.ts";
import { deriveThreadActivityRun } from "../state/threadExecution.ts";
import { dispatchGoat2Command } from "./commandMethod.ts";
import { subscribeGoat2Shell } from "./shellMethod.ts";
import { projectShellSnapshot } from "./shellProjection.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import {
  clearDefaultGoat2ThreadCursorStoreForTests,
  subscribeGoat2Thread,
} from "./threadMethod.ts";
import {
  applyThreadEvents,
  emptyThreadState,
  GOAT2_RESEND_QUESTION_ID,
  projectGoat2Thread,
} from "./threadProjection.ts";
import {
  getGoat2ChildCards,
  recordGoat2ThreadCard,
} from "./threadRegistry.ts";
import { makeGoat2Wire } from "./wire.ts";

const AT1 = "2026-12-03T10:00:00.000Z";
const AT2 = "2026-12-03T10:00:05.000Z";
const AT3 = "2026-12-03T10:00:10.000Z";

type LogLineBody = LogLine extends infer L
  ? L extends LogLine
    ? Omit<L, "v" | "seq" | "at"> & { readonly at?: string }
    : never
  : never;

const makeLine = (seq: number, body: LogLineBody): LogLine =>
  ({ ...body, v: 1, seq, at: body.at ?? AT1 }) as LogLine;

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
  engineRef: { driver: "codex", id: `provider-${id}` },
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

const createdLine = (seq = 1): LogLine =>
  makeLine(seq, {
    type: "thread.created",
    kind: "human",
    title: "Thread",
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
  });

const providers = [{ instanceId: ProviderInstanceId.make("codex"), displayName: "Codex" }] as const;

describe("GOAT 2 client-runtime thread-state UI parity", () => {
  it.live("syncs own ThreadCard on card_changed when activeRunId leads thread_event and refuses stale cards behind newestSeq", () =>
    Effect.gen(function* () {
      clearDefaultGoat2ThreadCursorStoreForTests();
      const baseCard = makeCard("t-ahead", { appliedSeq: 1, cardSeq: 1, status: "idle" });
      const aheadCard = makeCard("t-ahead", {
        appliedSeq: 1,
        cardSeq: 2,
        status: "running",
        activeRunId: "run-ahead",
        activeRunStartedAt: AT2,
      });
      let cardsSubId: string | undefined;
      const host = makeHostDouble({
        onSend: (frame) => {
          if (frame.type === "subscribe_cards") cardsSubId = frame.subId;
        },
        subscriptions: {
          subscribe_cards: [
            { type: "card_changed", card: baseCard },
            { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 1 } },
          ],
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
          subscribe_thread: [
            { type: "thread_event", threadId: "t-ahead", line: createdLine(1) },
            {
              type: "thread_caught_up",
              threadId: "t-ahead",
              cursor: { epoch: "ep-1", seq: 1 },
            },
          ],
        },
      });

      const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "home" });
      const shellQueue = yield* Queue.unbounded<unknown>();
      const shellFiber = yield* subscribeGoat2Shell(wire, {}, { includeRemote: true }).pipe(
        Stream.runForEach((item) => Queue.offer(shellQueue, item).pipe(Effect.asVoid)),
        Effect.forkScoped,
      );
      let shellItem = yield* Queue.take(shellQueue);
      while (typeof shellItem === "object" && shellItem !== null && (shellItem as { kind?: string }).kind !== "synchronized") {
        shellItem = yield* Queue.take(shellQueue);
      }
      const queue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
      const fiber = yield* subscribeGoat2Thread(wire, {
        threadId: ThreadId.make("t-ahead"),
      }).pipe(
        Stream.runForEach((item) => Queue.offer(queue, item).pipe(Effect.asVoid)),
        Effect.forkScoped,
      );

      let snapshot = yield* Queue.take(queue);
      while (snapshot.kind !== "snapshot") {
        snapshot = yield* Queue.take(queue);
      }
      let current = snapshot.projection;
      expect(current.runs).toEqual([]);

      expect(cardsSubId).toBeDefined();
      host.push({ type: "card_changed", subId: cardsSubId, card: aheadCard });
      let aheadActivity = deriveThreadActivityRun(current, providers);
      for (let i = 0; i < 4 && aheadActivity?.runId !== "run-ahead"; i += 1) {
        const nextItem = yield* Effect.timeoutOption(Queue.take(queue), "200 millis");
        if (nextItem._tag === "None") break;
        if (nextItem.value.kind === "snapshot") {
          current = nextItem.value.projection;
        } else if (nextItem.value.kind === "event") {
          current = applyOrchestrationV2ProjectionEvent(current, nextItem.value.event) ?? current;
        }
        aheadActivity = deriveThreadActivityRun(current, providers);
      }
      expect(aheadActivity?.runId).toBe("run-ahead");
      expect(aheadActivity?.status).toBe("running");

      // A newer finished log line overrides an older running card that has lower appliedSeq.
      const finishedState = applyThreadEvents(emptyThreadState("t-ahead"), "t-ahead", [
        createdLine(1),
        makeLine(2, { type: "run.started", runId: "run-ahead", inputIds: [], generation: 1, engineRef: null, at: AT2 }),
        makeLine(3, { type: "run.finished", runId: "run-ahead", outcome: "completed", at: AT3 }),
      ]);
      const projectedFinished = projectGoat2Thread(finishedState, { threadCard: aheadCard });
      expect(projectedFinished.runs.some((r) => r.status === "running")).toBe(false);
      expect(deriveThreadActivityRun(projectedFinished, providers)?.status).toBe("completed");

      yield* Fiber.interrupt(fiber);
      yield* Fiber.interrupt(shellFiber);
    }),
  );

  it.effect("drops active runs, queued runs, and live streaming items when card.fenced is set", () =>
    Effect.gen(function* () {
      const state = applyThreadEvents(emptyThreadState("t-fenced"), "t-fenced", [
        createdLine(1),
        makeLine(2, {
          type: "input.accepted",
          inputId: "in-1",
          text: "first",
          from: { kind: "user" },
          mode: "followup",
          clientRequestId: "req-1",
          startsRun: true,
        }),
        makeLine(3, { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null, at: AT2 }),
        makeLine(4, {
          type: "input.accepted",
          inputId: "in-2",
          text: "queued second",
          from: { kind: "user" },
          mode: "followup",
          clientRequestId: "req-2",
          at: AT2,
        }),
      ]);
      const streamingState = {
        ...state,
        streaming: { "stream-1": "still streaming" },
      };
      const fencedCard = makeCard("t-fenced", {
        status: "running",
        activeRunId: "run-1",
        appliedSeq: 4,
        fenced: { at: AT3, reason: "log_write_failed" },
      });
      const projection = projectGoat2Thread(streamingState, { threadCard: fencedCard });
      expect(
        projection.runs.some((r) => ["queued", "preparing", "starting", "running", "waiting"].includes(r.status)),
      ).toBe(false);
      expect(projection.turnItems.some((item) => item.status === "running")).toBe(false);
      expect(projection.messages.some((m) => m.streaming)).toBe(false);
    }),
  );

  it.effect("maps resend requests to pending user_input choices and resolves outcome resend or dropped", () =>
    Effect.gen(function* () {
      const resendCard = makeCard("t-resend", {
        status: "needs_you",
        needsYou: { kind: "resend", summary: "Delivery uncertain" },
        needsYouAt: AT2,
      });
      const inboxItem = {
        status: "open",
        dock: { threadId: "t-resend", requestId: "resend:run-1" },
        createdAt: AT2,
      } as unknown as DecisionItem;
      const shellSnap = projectShellSnapshot([resendCard], [], "host", [inboxItem]);
      expect(shellSnap.threads[0]?.pendingRuntimeRequest?.kind).toBe("user_input");

      const state = applyThreadEvents(emptyThreadState("t-resend"), "t-resend", [
        createdLine(1),
        makeLine(2, {
          type: "request.opened",
          requestId: "resend:run-1",
          runId: "run-1",
          itemId: null,
          kind: "resend",
          summary: "Host lost track of this message",
          context: "Choose whether to resend or drop the held message.",
          at: AT2,
        }),
      ]);
      const projection = projectGoat2Thread(state);
      const req = projection.runtimeRequests.find((r) => r.id === "resend:run-1");
      expect(req?.kind).toBe("user_input");
      expect(req?.status).toBe("pending");
      const item = projection.turnItems.find(
        (entry): entry is Extract<typeof entry, { type: "user_input_request" }> =>
          entry.type === "user_input_request",
      );
      expect(item?.questions[0]?.id).toBe(GOAT2_RESEND_QUESTION_ID);
      expect(item?.questions[0]?.options.map((o) => [o.label, o.value])).toEqual([
        ["Resend", "resend"],
        ["Drop", "dropped"],
      ]);

      const host = makeHostDouble();
      yield* Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          yield* dispatchGoat2Command(wire, {
            type: "runtime-request.respond",
            commandId: CommandId.make("cmd-resend"),
            threadId: ThreadId.make("t-resend"),
            requestId: RuntimeRequestId.make("resend:run-1"),
            answers: { [GOAT2_RESEND_QUESTION_ID]: "resend" },
          });
          yield* dispatchGoat2Command(wire, {
            type: "runtime-request.respond",
            commandId: CommandId.make("cmd-drop"),
            threadId: ThreadId.make("t-resend"),
            requestId: RuntimeRequestId.make("resend:run-1"),
            answers: { [GOAT2_RESEND_QUESTION_ID]: "dropped" },
          });
        }),
      );
      const commands = host.sent.filter((frame) => frame.type === "resolve_request");
      expect(commands).toEqual([
        expect.objectContaining({ requestId: "resend:run-1", outcome: "resend" }),
        expect.objectContaining({ requestId: "resend:run-1", outcome: "dropped" }),
      ]);
    }),
  );

  it.effect("emits run_interrupt_result on interrupted/unknown runs and populates providerTurns and nodes", () =>
    Effect.gen(function* () {
      // 1. Interrupted & unknown run.finished emit run_interrupt_result
      const interruptState = applyThreadEvents(emptyThreadState("t-int"), "t-int", [
        createdLine(1),
        makeLine(2, { type: "run.started", runId: "run-1", inputIds: [], generation: 1, engineRef: null, at: AT1 }),
        makeLine(3, { type: "run.finished", runId: "run-1", outcome: "interrupted", at: AT2 }),
        makeLine(4, { type: "run.started", runId: "run-2", inputIds: [], generation: 1, engineRef: null, at: AT2 }),
        makeLine(5, { type: "run.finished", runId: "run-2", outcome: "unknown", at: AT3 }),
      ]);
      const interruptProjection = projectGoat2Thread(interruptState);
      const interruptItems = interruptProjection.turnItems.filter(
        (item) => item.type === "run_interrupt_result",
      );
      expect(interruptItems.map((item) => item.runId)).toEqual(["run-1", "run-2"]);

      // 2. Starting run -> streaming clears providerStartingLabel -> finish marks turn completed
      const startingState = applyThreadEvents(emptyThreadState("t-turns"), "t-turns", [
        createdLine(1),
        makeLine(2, { type: "run.started", runId: "run-1", inputIds: [], generation: 1, engineRef: null, at: AT1 }),
      ]);
      const startingProj = projectGoat2Thread(startingState);
      expect(startingProj.runs[0]?.activeAttemptId).not.toBeNull();
      expect(deriveThreadActivityRun(startingProj, providers)?.providerStartingLabel).toBe(
        "Starting Codex",
      );

      const streamingProj = projectGoat2Thread({
        ...startingState,
        streaming: { "msg-1": "Working on it" },
      });
      expect(streamingProj.providerTurns.length).toBe(1);
      expect(streamingProj.providerTurns[0]?.runAttemptId).toBe(
        streamingProj.runs[0]?.activeAttemptId,
      );
      expect(deriveThreadActivityRun(streamingProj, providers)?.providerStartingLabel).toBeUndefined();

      const nativeAgent: NativeAgentSummary = {
        driver: "codex",
        subagentId: "native-1",
        runId: "run-1",
        status: "running",
        title: "Research",
        firstSeq: 2,
        lastSeq: 2,
        firstAt: AT1,
        lastAt: AT2,
      };
      const finishedState = {
        ...applyThreadEvents(startingState, "t-turns", [
          makeLine(3, { type: "run.finished", runId: "run-1", outcome: "completed", at: AT3 }),
        ]),
        nativeAgents: [nativeAgent],
      };
      const finishedProj = projectGoat2Thread(finishedState);
      expect(finishedProj.providerTurns[0]?.status).toBe("completed");
      expect(finishedProj.nodes.some((n) => n.kind === "root_turn" && n.runId === "run-1")).toBe(
        true,
      );
      expect(finishedProj.nodes.some((n) => n.kind === "subagent")).toBe(true);
    }),
  );

  it.effect("tracks remote delegate_task background children, avoids cross-machine threadId collisions, and forwards card.goal", () =>
    Effect.gen(function* () {
      const localParent = makeCard("shared-parent", {
        title: "Local Parent",
        status: "idle",
        ...({ goal: { objective: "Ship phone parity", status: "active", checks: 2 } } as Partial<ThreadCard>),
      });
      const remoteParent = makeCard("shared-parent", {
        title: "Remote Worker B Parent",
        machine: { nodeId: "worker-b", name: "Worker B" },
        status: "idle",
      });
      const localDelegatedChild = makeCard("child-x", {
        title: "Home delegated child",
        machine: { nodeId: "worker-a", name: "Worker A" },
        launchedBy: {
          kind: "launch",
          via: "delegate_task",
          threadId: "shared-parent",
          environmentId: "home",
          environmentLabel: "Home",
          threadTitle: "Local Parent",
        },
        status: "running",
        activeRunId: "r-local-del",
        activeRunStartedAt: AT2,
      });
      const foreignDelegatedChild = makeCard("child-x", {
        title: "Foreign delegated child",
        machine: { nodeId: "worker-c", name: "Worker C" },
        launchedBy: {
          kind: "launch",
          via: "delegate_task",
          threadId: "shared-parent",
          environmentId: "worker-b",
          environmentLabel: "Worker B",
          threadTitle: "Remote Worker B Parent",
        },
        status: "running",
        activeRunId: "r-foreign-del",
        activeRunStartedAt: AT2,
      });

      const snap = projectShellSnapshot(
        [localParent, remoteParent, localDelegatedChild, foreignDelegatedChild],
        [],
        "machine",
        [],
        "home",
      );
      const localShell = snap.threads.find((t) => t.id === "shared-parent");
      expect(localShell?.pendingBackgroundTasks).toEqual([
        expect.objectContaining({
          kind: "subagent",
          description: "Home delegated child",
          childThreadId: "goat2-remote:worker-a:child-x",
        }),
      ]);
      expect(localShell?.goal).toMatchObject({ objective: "Ship phone parity", status: "active" });

      // threadRegistry must isolate bare threadId across machines
      const host = makeHostDouble();
      yield* Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "home" });
          recordGoat2ThreadCard(wire, localParent);
          recordGoat2ThreadCard(wire, remoteParent);
          recordGoat2ThreadCard(wire, localDelegatedChild);
          recordGoat2ThreadCard(wire, foreignDelegatedChild);

          const homeChildren = getGoat2ChildCards(wire, "shared-parent");
          expect(homeChildren.map((c) => `${c.machine?.nodeId}:${c.id}`)).toEqual([
            "worker-a:child-x",
          ]);
          const workerBChildren = getGoat2ChildCards(wire, "goat2-remote:worker-b:shared-parent");
          expect(workerBChildren.map((c) => `${c.machine?.nodeId}:${c.id}`)).toEqual([
            "worker-c:child-x",
          ]);
        }),
      );

      // threadProjection childCardsById must keep two remote children with same bare id + card.goal on providerThreads
      const secondLocalDelegated = {
        ...foreignDelegatedChild,
        title: "Second delegated child",
        launchedBy: {
          kind: "launch" as const,
          via: "delegate_task" as const,
          threadId: "shared-parent",
          environmentId: "home",
          environmentLabel: "Home",
          threadTitle: "Local Parent",
        },
      };
      const proj = projectGoat2Thread(
        applyThreadEvents(emptyThreadState("shared-parent"), "shared-parent", [createdLine(1)]),
        {
          threadCard: localParent,
          childCards: [localDelegatedChild, secondLocalDelegated],
        },
      );
      expect(proj.subagents.map((s) => s.childThreadId).sort()).toEqual([
        "goat2-remote:worker-a:child-x",
        "goat2-remote:worker-c:child-x",
      ]);
      expect(proj.providerThreads[0]?.goal).toMatchObject({
        objective: "Ship phone parity",
        status: "active",
      });
    }),
  );

  it.effect("preserves remote-parent background isolation and local delegated child identity in subscribeGoat2Shell", () =>
    Effect.gen(function* () {
      const workerA = { nodeId: "worker-a", name: "Worker A" };
      // Remote parent with NO children of its own sharing bare id "shared-parent" with local host.
      const remoteParentNoChildren = makeCard("shared-parent", {
        title: "Remote Parent Without Children",
        machine: workerA,
        status: "idle",
        cardSeq: 1,
      });
      // Remote child on worker-a launched by LOCAL host ("home") thread "shared-parent".
      const remoteChildOfLocalHost = makeCard("child-for-home", {
        title: "Delegated by Home",
        machine: workerA,
        launchedBy: {
          kind: "launch",
          via: "delegate_task",
          threadId: "shared-parent",
          environmentId: "home",
          environmentLabel: "Home",
          threadTitle: "Local Parent",
        },
        status: "running",
        activeRunId: "r-home-child",
        activeRunStartedAt: AT2,
        cardSeq: 2,
      });
      // Remote parent on worker-a that delegates a child onto the LOCAL host ("home").
      const remoteParentWithLocalChild = makeCard("rem-parent", {
        title: "Remote Parent With Local Child",
        machine: workerA,
        status: "idle",
        cardSeq: 3,
      });
      const localDelegatedChild = makeCard("local-worker-child", {
        title: "Local Child Delegated From Worker A",
        launchedBy: {
          kind: "launch",
          via: "delegate_task",
          threadId: "rem-parent",
          environmentId: "worker-a",
          environmentLabel: "Worker A",
          threadTitle: "Remote Parent With Local Child",
        },
        status: "running",
        activeRunId: "r-local-child",
        activeRunStartedAt: AT2,
        cardSeq: 4,
      });

      const host = makeHostDouble({
        subscriptions: {
          subscribe_cards: [
            { type: "card_changed", card: remoteParentNoChildren },
            { type: "card_changed", card: remoteChildOfLocalHost },
            { type: "card_changed", card: remoteParentWithLocalChild },
            { type: "card_changed", card: localDelegatedChild },
            { type: "cards_caught_up", cursor: { epoch: "e-rem", cardSeq: 4 } },
          ],
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
        },
      });

      const snapshotItem = yield* Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "home" });
          return yield* subscribeGoat2Shell(wire, {}, { includeRemote: true }).pipe(
            Stream.filter((entry) => entry.kind === "snapshot"),
            Stream.runHead,
            Effect.map(Option.getOrThrow),
          );
        }),
      );
      if (snapshotItem.kind !== "snapshot") throw new Error("expected snapshot");

      // P1 #1: remoteParentNoChildren must NOT inherit remoteChildOfLocalHost via stripped scopedById fallback.
      const noChildShell = snapshotItem.snapshot.threads.find(
        (t) => t.id === "goat2-remote:worker-a:shared-parent",
      );
      expect(noChildShell?.pendingBackgroundTasks).toEqual([]);

      // P1 #2: localDelegatedChild must keep its bare local childThreadId (not rewritten to goat2-remote:worker-a:*).
      const remoteWithLocalShell = snapshotItem.snapshot.threads.find(
        (t) => t.id === "goat2-remote:worker-a:rem-parent",
      );
      expect(remoteWithLocalShell?.pendingBackgroundTasks).toEqual([
        expect.objectContaining({
          kind: "subagent",
          description: "Local Child Delegated From Worker A",
          childThreadId: "local-worker-child",
        }),
      ]);

      // Also verify engine start-failure resend hold stays failed (not user_input) in shellProjection.
      const failedStartCard = makeCard("t-failed-start", {
        status: "needs_you",
        needsYou: { kind: "resend", summary: "The engine could not start. Retry or drop?" },
        latestRunOutcome: "failed",
        openAsks: 0,
        openResends: 1,
      });
      const failedStartSnap = projectShellSnapshot(
        [failedStartCard],
        [],
        "machine",
        [{ id: "d-fs", status: "open", dock: { threadId: "t-failed-start", requestId: "resend:r1" }, createdAt: AT1 } as unknown as DecisionItem],
        "home",
      );
      expect(failedStartSnap.threads[0]?.status).toBe("failed");
      expect(failedStartSnap.threads[0]?.pendingRuntimeRequest).toBeNull();
    }),
  );
});
