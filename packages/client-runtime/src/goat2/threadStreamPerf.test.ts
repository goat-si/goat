import { describe, expect, it } from "@effect/vitest";
import {
  EnvironmentId,
  MessageId,
  OrchestrationV2ConversationMessage,
  OrchestrationV2ThreadProjection,
  ThreadId,
  type OrchestrationV2ThreadStreamItem,
} from "@goat2/contracts";
import type { LogLine, ThreadCard, TurnItem } from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import {
  applyOrchestrationV2ProjectionEvent,
  getProjectionArrayReplacementIndex,
} from "../state/orchestrationV2Projection.ts";
import { createEnvironmentThreadDetailAtoms } from "../state/threadDetail.ts";
import { EMPTY_ENVIRONMENT_THREAD_STATE, type EnvironmentThreadState } from "../state/threadState.ts";
import { subscribeGoat2Shell } from "./shellMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import {
  clearDefaultGoat2ThreadCursorStoreForTests,
  subscribeGoat2Thread,
} from "./threadMethod.ts";
import { emptyThreadState, projectGoat2Thread } from "./threadProjection.ts";
import { makeGoat2Wire } from "./wire.ts";

const AT1 = "2026-12-05T10:00:00.000Z";
const AT2 = "2026-12-05T10:00:05.000Z";
const AT3 = "2026-12-05T10:00:10.000Z";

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
    modelSelection: { instanceId: "codex", model: "claude-opus-5-5" },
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
    title: "Long Coordinator Thread",
    projectId: "proj-1",
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "claude-opus-5-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    followUpMode: "steer",
  });

const makeToolItem = (id: string, runId: string, ordinal: number): TurnItem =>
  ({
    id,
    threadId: "t-perf",
    runId,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status: "completed",
    title: null,
    startedAt: AT2,
    completedAt: AT2,
    updatedAt: AT2,
    type: "command_execution",
    input: "rg foo",
    output: "match",
  }) as TurnItem;

describe("GOAT 2 long-thread stream performance invariants (Slice 1)", () => {
  it.live("skips full snapshots on routine own-thread and running-child card_changed, while preserving overlay and terminal child updates", () =>
    Effect.gen(function* () {
      clearDefaultGoat2ThreadCursorStoreForTests();
      const parentCard = makeCard("t-perf", {
        appliedSeq: 2,
        cardSeq: 2,
        status: "running",
        activeRunId: "run-1",
        activeRunStartedAt: AT1,
      });
      const childCard = makeCard("t-child-1", {
        parent: { threadId: "t-perf", byItemId: "item-child-1" },
        appliedSeq: 1,
        cardSeq: 3,
        status: "running",
        activeRunId: "child-run-1",
        activeRunStartedAt: AT1,
        latestAnswerExcerpt: "step 1",
      });

      let cardsSubId: string | undefined;
      let threadSubId: string | undefined;
      const host = makeHostDouble({
        onSend: (frame) => {
          if (frame.type === "subscribe_cards") cardsSubId = frame.subId;
          if (frame.type === "subscribe_thread") threadSubId = frame.subId;
        },
        subscriptions: {
          subscribe_cards: [
            { type: "card_changed", card: parentCard },
            { type: "card_changed", card: childCard },
            { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 3 } },
          ],
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
          subscribe_thread: [
            { type: "thread_event", threadId: "t-perf", line: createdLine(1) },
            {
              type: "thread_event",
              threadId: "t-perf",
              line: makeLine(2, {
                type: "run.started",
                runId: "run-1",
                generation: 1,
                engineRef: null,
                inputIds: [],
              }),
            },
            {
              type: "thread_caught_up",
              threadId: "t-perf",
              cursor: { epoch: "ep-1", seq: 2 },
              card: parentCard,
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
      while (
        typeof shellItem === "object" &&
        shellItem !== null &&
        (shellItem as { kind?: string }).kind !== "synchronized"
      ) {
        shellItem = yield* Queue.take(shellQueue);
      }

      const queue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
      const fiber = yield* subscribeGoat2Thread(wire, {
        threadId: ThreadId.make("t-perf"),
      }).pipe(
        Stream.runForEach((item) => Queue.offer(queue, item).pipe(Effect.asVoid)),
        Effect.forkScoped,
      );

      // Drain initial snapshot + synchronized
      let item = yield* Queue.take(queue);
      while (item.kind !== "synchronized") {
        item = yield* Queue.take(queue);
      }
      expect(cardsSubId).toBeDefined();
      expect(threadSubId).toBeDefined();

      // 1. Push 5 routine own-thread card_changed updates (appliedSeq/cardSeq/excerpt churn while running)
      for (let i = 1; i <= 5; i += 1) {
        host.push({
          type: "card_changed",
          subId: cardsSubId,
          card: {
            ...parentCard,
            appliedSeq: 2 + i,
            cardSeq: 3 + i,
            latestAnswerExcerpt: `streaming chunk ${i}`,
            updatedAt: AT2,
          },
        });
      }

      // 2. Push 5 routine running child card_changed updates (excerpt churn while child is running)
      for (let i = 1; i <= 5; i += 1) {
        host.push({
          type: "card_changed",
          subId: cardsSubId,
          card: {
            ...childCard,
            appliedSeq: 1 + i,
            cardSeq: 10 + i,
            latestAnswerExcerpt: `child progress ${i}`,
            updatedAt: AT2,
          },
        });
      }

      // 3. Push live thread_usage frame -> should emit O(1) provider-thread.updated event, NOT snapshot
      host.push({
        type: "thread_usage",
        subId: threadSubId,
        threadId: "t-perf",
        usage: { usedTokens: 42_000, maxTokens: 200_000 },
        updatedAt: AT2,
      });

      const received: Array<OrchestrationV2ThreadStreamItem> = [];
      for (let i = 0; i < 20; i += 1) {
        const next = yield* Effect.timeoutOption(Queue.take(queue), "120 millis");
        if (Option.isNone(next)) break;
        received.push(next.value);
      }

      const snapshots = received.filter((entry) => entry.kind === "snapshot");
      expect(snapshots).toHaveLength(0);
      const usageEvents = received.filter(
        (entry) => entry.kind === "event" && entry.event.type === "provider-thread.updated",
      );
      expect(usageEvents).toHaveLength(1);
      if (usageEvents[0]?.kind === "event" && usageEvents[0].event.type === "provider-thread.updated") {
        expect(usageEvents[0].event.payload.contextUsage?.usedTokens).toBe(42_000);
        expect(usageEvents[0].event.payload.contextUsage?.maxTokens).toBe(200_000);
      }

      // 4. Child transitions to completed with final excerpt -> MUST emit snapshot with final result!
      host.push({
        type: "card_changed",
        subId: cardsSubId,
        card: {
          ...childCard,
          appliedSeq: 10,
          cardSeq: 20,
          status: "idle",
          activeRunId: null,
          latestRunCompletedAt: AT3,
          latestRunOutcome: "completed",
          latestAnswerExcerpt: "Final child answer",
          updatedAt: AT3,
        },
      });

      const terminalChildItem = yield* Effect.timeoutOption(Queue.take(queue), "300 millis");
      expect(Option.isSome(terminalChildItem)).toBe(true);
      if (Option.isSome(terminalChildItem) && terminalChildItem.value.kind === "snapshot") {
        const child = terminalChildItem.value.projection.subagents.find((s) => s.id === "t-child-1");
        expect(child?.status).toBe("completed");
        expect(child?.result).toBe("Final child answer");
      } else {
        throw new Error("Expected snapshot when child card became terminal");
      }

      // 5. Real own-thread overlay change (fenced) -> MUST emit snapshot immediately!
      host.push({
        type: "card_changed",
        subId: cardsSubId,
        card: {
          ...parentCard,
          appliedSeq: 12,
          cardSeq: 21,
          fenced: { at: AT3, reason: "log_write_failed" },
          updatedAt: AT3,
        },
      });
      const fencedItem = yield* Effect.timeoutOption(Queue.take(queue), "300 millis");
      expect(Option.isSome(fencedItem)).toBe(true);
      expect(Option.isSome(fencedItem) && fencedItem.value.kind).toBe("snapshot");

      yield* Fiber.interrupt(fiber);
      yield* Fiber.interrupt(shellFiber);
    }),
  );

  it.live("throttles saveBaseline across rapid live item.completed frames and flushes final state on close", () =>
    Effect.gen(function* () {
      clearDefaultGoat2ThreadCursorStoreForTests();
      let threadSubId: string | undefined;
      let baselineCalls = 0;
      let lastSavedSeq = 0;
      const host = makeHostDouble({
        onSend: (frame) => {
          if (frame.type === "subscribe_thread") threadSubId = frame.subId;
        },
        subscriptions: {
          subscribe_thread: [
            { type: "thread_event", threadId: "t-perf", line: createdLine(1) },
            {
              type: "thread_event",
              threadId: "t-perf",
              line: makeLine(2, {
                type: "run.started",
                runId: "run-1",
                generation: 1,
                engineRef: null,
                inputIds: [],
              }),
            },
            {
              type: "thread_caught_up",
              threadId: "t-perf",
              cursor: { epoch: "ep-1", seq: 2 },
            },
          ],
        },
      });

      const wire = yield* makeGoat2Wire(host.socket);
      const queue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
      const fiber = yield* subscribeGoat2Thread(
        wire,
        { threadId: ThreadId.make("t-perf") },
        {
          saveBaseline: (_envId, _threadId, baseline) => {
            baselineCalls += 1;
            lastSavedSeq = baseline?.cursor.seq ?? 0;
          },
        },
      ).pipe(
        Stream.runForEach((item) => Queue.offer(queue, item).pipe(Effect.asVoid)),
        Effect.forkScoped,
      );

      let item = yield* Queue.take(queue);
      while (item.kind !== "synchronized") {
        item = yield* Queue.take(queue);
      }
      expect(baselineCalls).toBe(1);
      expect(lastSavedSeq).toBe(2);

      // Push 10 rapid item.completed lines inside the 2s throttle window
      for (let i = 1; i <= 10; i += 1) {
        host.push({
          type: "thread_event",
          subId: threadSubId,
          threadId: "t-perf",
          line: makeLine(2 + i, {
            type: "item.completed",
            runId: "run-1",
            item: makeToolItem(`tool-${i}`, "run-1", i),
            engineLocator: null,
          }),
        });
      }

      for (let i = 0; i < 10; i += 1) {
        yield* Queue.take(queue);
      }

      // Should remain throttled (no synchronous saveBaseline per line!)
      expect(baselineCalls).toBe(1);

      // Interrupting the stream flushes the pending trailing baseline write
      yield* Fiber.interrupt(fiber);
      expect(baselineCalls).toBe(2);
      expect(lastSavedSeq).toBe(12);
    }),
  );

  it("preserves O(1) message replacement hints and keeps quiet-derived atoms stable on streamed assistant text deltas", () => {
    const baseState = emptyThreadState("t-atoms");
    const baseProj = projectGoat2Thread({
      ...baseState,
      lines: [
        createdLine(1),
        makeLine(2, {
          type: "run.started",
          runId: "run-1",
          generation: 1,
          engineRef: null,
          inputIds: [],
        }),
      ],
      streaming: { "msg-1": "Hello" },
      streamKinds: { "msg-1": "assistant_text" },
    });

    const msg0 = baseProj.messages[0]!;
    const updatedMessage = Schema.decodeUnknownSync(OrchestrationV2ConversationMessage)({
      ...msg0,
      text: "Hello world",
      updatedAt: DateTime.makeUnsafe(AT2),
    });

    const afterMsg = applyOrchestrationV2ProjectionEvent(baseProj, {
      id: "evt-1" as never,
      threadId: baseProj.thread.id,
      runId: msg0.runId ?? undefined,
      occurredAt: DateTime.makeUnsafe(AT2),
      type: "message.updated",
      payload: updatedMessage,
    });
    expect(afterMsg).not.toBeNull();
    expect(getProjectionArrayReplacementIndex(baseProj.messages, afterMsg!.messages)).toBe(0);

    const envId = EnvironmentId.make("env-1");
    const tid = baseProj.thread.id;
    const initialResult: AsyncResult.AsyncResult<EnvironmentThreadState, never> =
      AsyncResult.success({
        ...EMPTY_ENVIRONMENT_THREAD_STATE,
        status: "live",
        sequence: 1,
        data: Option.some(baseProj),
      });
    const stateAtom = Atom.make(initialResult);
    const details = createEnvironmentThreadDetailAtoms(() => stateAtom);
    const registry = AtomRegistry.make();
    const ref = { environmentId: envId, threadId: tid };

    let quietUpdates = 0;
    let pendingReqUpdates = 0;
    let pendingHandoffUpdates = 0;
    let queueUpdates = 0;
    let queuedCountUpdates = 0;
    let runStopUpdates = 0;
    let checkpointUpdates = 0;

    registry.subscribe(details.quietThreadAtom(ref), () => { quietUpdates += 1; });
    registry.subscribe(details.pendingRequestsAtom(ref), () => { pendingReqUpdates += 1; });
    registry.subscribe(details.pendingHandoffsAtom(ref), () => { pendingHandoffUpdates += 1; });
    registry.subscribe(details.queueWorkflowAtom(ref), () => { queueUpdates += 1; });
    registry.subscribe(details.queuedCountAtom(ref), () => { queuedCountUpdates += 1; });
    registry.subscribe(details.runStopAtom(ref), () => { runStopUpdates += 1; });
    registry.subscribe(details.checkpointSummariesAtom(ref), () => { checkpointUpdates += 1; });

    // Read initial values
    registry.get(details.quietThreadAtom(ref));
    registry.get(details.pendingRequestsAtom(ref));
    registry.get(details.pendingHandoffsAtom(ref));
    registry.get(details.queueWorkflowAtom(ref));
    registry.get(details.queuedCountAtom(ref));
    registry.get(details.runStopAtom(ref));
    registry.get(details.checkpointSummariesAtom(ref));

    quietUpdates = 0;
    pendingReqUpdates = 0;
    pendingHandoffUpdates = 0;
    queueUpdates = 0;
    queuedCountUpdates = 0;
    runStopUpdates = 0;
    checkpointUpdates = 0;

    // Emit a streamed assistant text delta (turn-item.updated + message.updated)
    const item0 = baseProj.turnItems.find((t) => t.type === "assistant_message")!;
    const afterItem = applyOrchestrationV2ProjectionEvent(baseProj, {
      id: "evt-2" as never,
      threadId: tid,
      runId: item0.runId ?? undefined,
      occurredAt: DateTime.makeUnsafe(AT2),
      type: "turn-item.updated",
      payload: { ...item0, text: "Hello world!", updatedAt: DateTime.makeUnsafe(AT2) } as never,
    })!;
    const afterBoth = applyOrchestrationV2ProjectionEvent(afterItem, {
      id: "evt-3" as never,
      threadId: tid,
      runId: msg0.runId ?? undefined,
      occurredAt: DateTime.makeUnsafe(AT2),
      type: "message.updated",
      payload: { ...msg0, text: "Hello world!", updatedAt: DateTime.makeUnsafe(AT2) },
    })!;

    registry.set(
      stateAtom,
      AsyncResult.success({
        ...EMPTY_ENVIRONMENT_THREAD_STATE,
        status: "live",
        sequence: 2,
        data: Option.some(afterBoth as OrchestrationV2ThreadProjection),
      }),
    );

    expect(quietUpdates).toBe(0);
    expect(pendingReqUpdates).toBe(0);
    expect(pendingHandoffUpdates).toBe(0);
    expect(queueUpdates).toBe(0);
    expect(queuedCountUpdates).toBe(0);
    expect(runStopUpdates).toBe(0);
    expect(checkpointUpdates).toBe(0);
    expect(registry.get(details.assistantMessageTextAtom(ref, tid, item0.id as unknown as MessageId))).toBe(
      "Hello world!",
    );
  });

  it.live("clears checkpointCard startHold when card_changed supersedes it even if lastProjectedOwnCard was null, and suppresses ACP Registry object-driver churn", () =>
    Effect.gen(function* () {
      clearDefaultGoat2ThreadCursorStoreForTests();
      const heldCheckpointCard = makeCard("t-hold", {
        engineRef: null,
        appliedSeq: 2,
        cardSeq: 5,
        status: "running",
        activeRunId: "run-1",
        startHold: { runId: "run-1", reason: "active_native_turn" },
      });
      let cardsSubId: string | undefined;
      const host = makeHostDouble({
        onSend: (frame) => {
          if (frame.type === "subscribe_cards") cardsSubId = frame.subId;
        },
        subscriptions: {
          // Cards subscription has NOT yet delivered t-hold when thread_caught_up arrives.
          subscribe_cards: [{ type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 1 } }],
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
          subscribe_thread: [
            { type: "thread_event", threadId: "t-hold", line: createdLine(1) },
            {
              type: "thread_event",
              threadId: "t-hold",
              line: makeLine(2, {
                type: "run.started",
                runId: "run-1",
                generation: 1,
                engineRef: null,
                inputIds: [],
              }),
            },
            {
              type: "thread_caught_up",
              threadId: "t-hold",
              cursor: { epoch: "ep-1", seq: 2 },
              card: heldCheckpointCard,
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
      while (
        typeof shellItem === "object" &&
        shellItem !== null &&
        (shellItem as { kind?: string }).kind !== "synchronized"
      ) {
        shellItem = yield* Queue.take(shellQueue);
      }

      const queue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
      const fiber = yield* subscribeGoat2Thread(wire, {
        threadId: ThreadId.make("t-hold"),
      }).pipe(
        Stream.runForEach((item) => Queue.offer(queue, item).pipe(Effect.asVoid)),
        Effect.forkScoped,
      );

      let initial = yield* Queue.take(queue);
      while (initial.kind !== "snapshot") initial = yield* Queue.take(queue);
      expect(initial.projection.runs[0]?.startHold?.reason).toBe("unowned_turn");
      let syncItem = yield* Queue.take(queue);
      while (syncItem.kind !== "synchronized") syncItem = yield* Queue.take(queue);

      // Now card_changed arrives with higher cardSeq clearing startHold (with engineRef still null).
      const clearedCard = makeCard("t-hold", {
        engineRef: null,
        appliedSeq: 2,
        cardSeq: 6,
        status: "running",
        activeRunId: "run-1",
      });
      host.push({ type: "card_changed", subId: cardsSubId, card: clearedCard });

      const clearedItem = yield* Effect.timeoutOption(Queue.take(queue), "300 millis");
      expect(Option.isSome(clearedItem)).toBe(true);
      if (Option.isSome(clearedItem) && clearedItem.value.kind === "snapshot") {
        expect(clearedItem.value.projection.runs[0]?.startHold).toBeUndefined();
      } else {
        throw new Error("Expected snapshot clearing checkpointCard startHold");
      }

      // Now switch engineRef to an ACP Registry object driver (1 snapshot), then push 3 routine
      // card_changed frames with freshly allocated { acpRegistry: { agentId } } objects -> 0 snapshots!
      host.push({
        type: "card_changed",
        subId: cardsSubId,
        card: makeCard("t-hold", {
          engineRef: { driver: { acpRegistry: { agentId: "codex-acp" } }, id: "acp-1" },
          appliedSeq: 3,
          cardSeq: 7,
          status: "running",
          activeRunId: "run-1",
        }),
      });
      const acpInit = yield* Effect.timeoutOption(Queue.take(queue), "300 millis");
      expect(Option.isSome(acpInit) && acpInit.value.kind).toBe("snapshot");

      for (let i = 1; i <= 3; i += 1) {
        host.push({
          type: "card_changed",
          subId: cardsSubId,
          card: makeCard("t-hold", {
            engineRef: { driver: { acpRegistry: { agentId: "codex-acp" } }, id: "acp-1" },
            appliedSeq: 3 + i,
            cardSeq: 7 + i,
            status: "running",
            activeRunId: "run-1",
            latestAnswerExcerpt: `acp chunk ${i}`,
          }),
        });
      }
      const spurious = yield* Effect.timeoutOption(Queue.take(queue), "150 millis");
      expect(Option.isNone(spurious)).toBe(true);

      yield* Fiber.interrupt(fiber);
      yield* Fiber.interrupt(shellFiber);
    }),
  );
});
