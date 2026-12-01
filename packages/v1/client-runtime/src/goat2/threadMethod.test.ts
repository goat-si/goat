import { describe, expect, it } from "@effect/vitest";
import {
  OrchestrationV2GetThreadProjectionError,
  ThreadId,
  type OrchestrationV2ThreadStreamItem,
} from "@goat/contracts";
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import { applyOrchestrationV2ProjectionEvent } from "../state/orchestrationV2Projection.ts";
import { hasMissingPendingRequestCard } from "../state/threadPendingRequestCache.ts";
import { readGoat2ThreadPage, subscribeGoat2Thread } from "./threadMethod.ts";
import { applyThreadEvent, emptyThreadState } from "./threadProjection.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { Goat2WireClosedError, makeGoat2Wire } from "./wire.ts";

const AT = "2026-11-01T00:00:00.000Z";
const AT2 = "2026-11-01T00:01:00.000Z";
const TID = ThreadId.make("t-1");

const line = <T extends LogLine["type"]>(seq: number, body: Extract<LogLine, { type: T }>): LogLine => ({
  ...body,
  v: 1,
  seq,
  at: body.at ?? AT,
});

const baseItem = (id: string, ordinal = 0, runId: string | null = "run-1") => ({
  id,
  threadId: "t-1",
  runId,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal,
  status: "completed" as const,
  title: null,
  startedAt: AT,
  completedAt: AT,
  updatedAt: AT,
});

const card = (appliedSeq = 10): ThreadCard => ({
  id: "t-1",
  kind: "human",
  title: "Demo Thread",
  projectId: "proj-1",
  botId: null,
  parent: null,
  engine: {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    cwd: "/repo",
  },
  engineRef: null,
  status: "idle",
  needsYou: null,
  latestAnswerExcerpt: "Done",
  children: { total: 0, running: 0, needsYou: 0 },
  followUpMode: "steer",
  archivedAt: null,
  updatedAt: AT,
  epoch: "ep-1",
  appliedSeq,
  cardSeq: 1,
});

const createdLine = (seq = 1): LogLine =>
  line(seq, {
    type: "thread.created",
    kind: "human",
    title: "Demo Thread",
    projectId: "proj-1",
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo",
    },
    followUpMode: "steer",
    v: 1,
    seq,
    at: AT,
  });

describe("subscribeGoat2Thread", () => {
  it("replays a full run with requests and emits snapshot + synchronized, then live streaming, resync, completion, and reset", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(2, {
              type: "input.accepted",
              inputId: "in-1",
              from: { kind: "user" },
              mode: "followup",
              text: "Hello agent",
              clientRequestId: "c-1",
              v: 1,
              seq: 2,
              at: AT,
            }),
          },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(3, { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null, v: 1, seq: 3, at: AT }),
          },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(4, {
              type: "request.opened",
              requestId: "req-1",
              runId: "run-1",
              itemId: null,
              kind: "approval",
              summary: "Allow echo?",
              v: 1,
              seq: 4,
              at: AT,
            }),
          },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(5, { type: "request.resolved", requestId: "req-1", outcome: "accept", v: 1, seq: 5, at: AT }),
          },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(6, {
              type: "item.completed",
              runId: "run-1",
              item: { ...baseItem("ans-1", 1, "run-1"), type: "assistant_message", messageId: "ans-1", text: "First answer", streaming: false },
              engineLocator: null,
              v: 1,
              seq: 6,
              at: AT,
            }),
          },
          // GOAT 2-only screen_cell skipped cleanly
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(7, {
              type: "item.completed",
              runId: "run-1",
              item: { ...baseItem("sc-1", 2, "run-1"), type: "screen_cell", cellStatus: "completed", action: "click", durationMs: 5, images: [] },
              engineLocator: null,
              v: 1,
              seq: 7,
              at: AT,
            }),
          },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(8, { type: "run.finished", runId: "run-1", outcome: "completed", v: 1, seq: 8, at: AT }),
          },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 8 } },
        ],
      },
    });

    const res = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(subscribeGoat2Thread(wire, { threadId: TID }), (item) => Queue.offer(q, item)),
          );

          const snap = yield* Queue.take(q);
          const sync = yield* Queue.take(q);
          const sub = host.sent.find((f) => f.type === "subscribe_thread");
          if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscribe_thread");

          // Start run-2 and stream assistant, reasoning, plan, and command_output
          host.push({
            type: "thread_event",
            subId: sub.subId,
            threadId: "t-1",
            line: line(9, { type: "run.started", runId: "run-2", inputIds: [], generation: 1, engineRef: null, v: 1, seq: 9, at: AT2 }),
          });
          const run2Snap = yield* Queue.take(q);

          host.push({
            type: "item_started",
            subId: sub.subId,
            threadId: "t-1",
            item: { ...baseItem("cmd-1", 3, "run-2"), status: "running", type: "command_execution", input: "echo ok" },
          });
          const cmdStarted = yield* Queue.take(q);

          host.push({
            type: "text_append",
            subId: sub.subId,
            threadId: "t-1",
            itemId: "cmd-1",
            streamKind: "command_output",
            offset: 0,
            text: "ok\n",
          });
          const cmdOut = yield* Queue.take(q);

          // Assistant streaming with reused id "ans-1", then gap -> triggers resync_item!
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-1", itemId: "ans-1", offset: 0, text: "Hel" });
          const stream1 = yield* Queue.take(q);
          const msg1 = yield* Queue.take(q);

          // Gap at offset 20 triggers resync_item and emits nothing.
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-1", itemId: "ans-1", offset: 20, text: "broken" });
          // Replace recovers cleanly.
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-1", itemId: "ans-1", offset: 0, text: "Hello world", replace: true });
          const stream2 = yield* Queue.take(q);
          const msg2 = yield* Queue.take(q);

          // Reasoning and plan streaming
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-1", itemId: "r-1", streamKind: "reasoning_text", offset: 0, text: "thinking" });
          const reasoningEvt = yield* Queue.take(q);
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-1", itemId: "p-1", streamKind: "plan_text", offset: 0, text: "# Plan" });
          const planEvt = yield* Queue.take(q);

          // item.completed supersedes streaming for run-2's ans-1
          host.push({
            type: "thread_event",
            subId: sub.subId,
            threadId: "t-1",
            line: line(10, {
              type: "item.completed",
              runId: "run-2",
              item: { ...baseItem("ans-1", 4, "run-2"), type: "assistant_message", messageId: "ans-2", text: "Hello world!", streaming: false },
              engineLocator: null,
              v: 1,
              seq: 10,
              at: AT2,
            }),
          });
          const ansDone = yield* Queue.take(q);
          const ansMsgDone = yield* Queue.take(q);

          // Unknown / workspace_preparation live item_started produces no emission; reset re-buffers until caught_up
          host.push({
            type: "item_started",
            subId: sub.subId,
            threadId: "t-1",
            item: { ...baseItem("wp-1", 5, "run-2"), type: "workspace_preparation", error: "err", canRetry: true, log: null },
          });
          host.push({ type: "thread_reset", subId: sub.subId, threadId: "t-1", reason: "epoch_changed", epoch: "ep-2" });
          host.push({ type: "thread_event", subId: sub.subId, threadId: "t-1", line: createdLine(1) });
          host.push({ type: "thread_caught_up", subId: sub.subId, threadId: "t-1", cursor: { epoch: "ep-2", seq: 1 } });
          const resetSnap = yield* Queue.take(q);
          const resetSync = yield* Queue.take(q);

          yield* Fiber.interrupt(fiber);
          return {
            snap, sync, run2Snap, cmdStarted, cmdOut, stream1, msg1, stream2, msg2,
            reasoningEvt, planEvt, ansDone, ansMsgDone, resetSnap, resetSync, sent: host.sent,
          };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(res.snap.kind).toBe("snapshot");
    expect(res.sync.kind).toBe("synchronized");
    if (res.snap.kind !== "snapshot") throw new Error("expected snapshot");
    expect(res.snap.projection.thread.title).toBe("Demo Thread");
    expect(res.snap.projection.runs).toHaveLength(1);
    expect(res.snap.projection.runtimeRequests).toHaveLength(1);
    expect(res.snap.projection.runtimeRequests[0]?.status).toBe("resolved");
    expect(hasMissingPendingRequestCard(res.snap.projection)).toBe(false);
    // screen_cell was skipped
    expect(res.snap.projection.turnItems.some((i) => i.id === "sc-1")).toBe(false);

    // Resync was sent on the wire for the offset gap
    expect(res.sent.some((f) => f.type === "resync_item" && f.itemId === "ans-1")).toBe(true);

    // Live events apply cleanly through v1's applyOrchestrationV2ProjectionEvent
    expect(res.cmdStarted).toMatchObject({ kind: "event", event: { type: "turn-item.updated", payload: { type: "command_execution", id: "cmd-1" } } });
    expect(res.cmdOut).toMatchObject({ kind: "event", event: { type: "turn-item.updated", payload: { type: "command_execution", id: "cmd-1", output: "ok\n" } } });
    expect(res.stream1).toMatchObject({ kind: "event", event: { type: "turn-item.updated", payload: { type: "assistant_message", id: "goat2-run:run-2:ans-1", text: "Hel", streaming: true } } });
    expect(res.msg1).toMatchObject({ kind: "event", event: { type: "message.updated", payload: { text: "Hel", streaming: true } } });
    expect(res.stream2).toMatchObject({ kind: "event", event: { type: "turn-item.updated", payload: { type: "assistant_message", text: "Hello world", streaming: true } } });
    expect(res.reasoningEvt).toMatchObject({ kind: "event", event: { type: "turn-item.updated", payload: { type: "reasoning", text: "thinking", streaming: true } } });
    expect(res.planEvt).toMatchObject({ kind: "event", event: { type: "turn-item.updated", payload: { type: "proposed_plan", markdown: "# Plan", streaming: true } } });
    expect(res.ansDone).toMatchObject({ kind: "event", event: { type: "turn-item.updated", payload: { type: "assistant_message", id: "goat2-run:run-2:ans-1", text: "Hello world!", streaming: false } } });
    expect(res.ansMsgDone).toMatchObject({ kind: "event", event: { type: "message.updated", payload: { text: "Hello world!", streaming: false } } });

    if (res.run2Snap.kind === "snapshot" && res.cmdStarted.kind === "event" && res.cmdOut.kind === "event") {
      const afterStart = applyOrchestrationV2ProjectionEvent(res.run2Snap.projection, res.cmdStarted.event);
      const afterOut = applyOrchestrationV2ProjectionEvent(afterStart, res.cmdOut.event);
      expect(afterOut?.turnItems.find((i) => i.id === "cmd-1")).toMatchObject({ output: "ok\n" });
    }

    // Sequence numbers are strictly increasing across snapshot -> events -> reset snapshot
    const seqs = [
      res.snap.snapshotSequence,
      res.run2Snap.kind === "snapshot" ? res.run2Snap.snapshotSequence : -1,
      res.cmdStarted.kind === "event" ? res.cmdStarted.sequence : -1,
      res.cmdOut.kind === "event" ? res.cmdOut.sequence : -1,
      res.stream1.kind === "event" ? res.stream1.sequence : -1,
      res.msg1.kind === "event" ? res.msg1.sequence : -1,
      res.stream2.kind === "event" ? res.stream2.sequence : -1,
      res.msg2.kind === "event" ? res.msg2.sequence : -1,
      res.reasoningEvt.kind === "event" ? res.reasoningEvt.sequence : -1,
      res.planEvt.kind === "event" ? res.planEvt.sequence : -1,
      res.ansDone.kind === "event" ? res.ansDone.sequence : -1,
      res.ansMsgDone.kind === "event" ? res.ansMsgDone.sequence : -1,
      res.resetSnap.kind === "snapshot" ? res.resetSnap.snapshotSequence : -1,
    ];
    for (let i = 1; i < seqs.length; i++) {
      expect(seqs[i]).toBeGreaterThan(seqs[i - 1]!);
    }
    expect(res.resetSync.kind).toBe("synchronized");
  });

  it("backfills older lines via read_page when replay starts at a checkpoint past seq 1, and tolerates read_page refusal", async () => {
    const checkpointLine: LogLine = line(10, {
      type: "checkpoint",
      card: card(10),
      fold: {
        activeRunId: null,
        activeRunInputIds: [],
        activeRunReachedEngine: false,
        queuedInputs: [],
        heldInputs: [],
        openRequests: [{ requestId: "req-open", runId: null, itemId: null, kind: "question", summary: "Need input?" }],
        runningChildIds: [],
        lastRunOutcome: "completed",
        counters: { runs: 1, items: 1, inputs: 1 },
      },
      v: 1,
      seq: 10,
      at: AT2,
    });
    const olderLine = line(5, {
      type: "item.completed",
      runId: "run-0",
      item: { ...baseItem("old-1", 0, "run-0"), type: "assistant_message", messageId: "old-1", text: "Older history", streaming: false },
      engineLocator: null,
      v: 1,
      seq: 5,
      at: AT,
    });

    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: checkpointLine },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 10 } },
        ],
      },
      read: (frame) =>
        frame.type === "read_page"
          ? { type: "page", reqId: frame.reqId, threadId: frame.threadId, lines: [createdLine(1), olderLine], hasMore: false }
          : undefined,
    });

    const first = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          return yield* Stream.runCollect(Stream.take(subscribeGoat2Thread(wire, { threadId: TID }), 2));
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    const [snap, sync] = Array.from(first);
    expect(snap?.kind).toBe("snapshot");
    expect(sync?.kind).toBe("synchronized");
    if (snap?.kind !== "snapshot") throw new Error("expected snapshot");
    expect(snap.projection.turnItems.some((i) => i.id === "old-1")).toBe(true);
    expect(hasMissingPendingRequestCard(snap.projection)).toBe(false);
    expect(host.sent.some((f) => f.type === "read_page" && f.before === 10)).toBe(true);

    // Refused read_page does NOT fail the stream!
    const refusedHost = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: checkpointLine },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 10 } },
        ],
      },
      read: (frame) =>
        frame.type === "read_page"
          ? { type: "error", reqId: frame.reqId, code: "not_available", message: "compacted" }
          : undefined,
    });
    const refusedItems = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(refusedHost.socket);
          return yield* Stream.runCollect(Stream.take(subscribeGoat2Thread(wire, { threadId: TID }), 2));
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(Array.from(refusedItems).map((i) => i.kind)).toEqual(["snapshot", "synchronized"]);

    // acceptBoundedSnapshot: true skips automatic read_page backfill.
    const boundedHost = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: checkpointLine },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 10 } },
        ],
      },
    });
    const boundedItems = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(boundedHost.socket);
          return yield* Stream.runCollect(
            Stream.take(subscribeGoat2Thread(wire, { threadId: TID, acceptBoundedSnapshot: true }), 2),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(Array.from(boundedItems).map((i) => i.kind)).toEqual(["snapshot", "synchronized"]);
    expect(boundedHost.sent.some((f) => f.type === "read_page")).toBe(false);
  });

  it("handles thread_missing before and after live, subscription refusal, and wire drop", async () => {
    // 1. thread_missing before caught_up -> fails with OrchestrationV2GetThreadProjectionError
    const missingCold = makeHostDouble({
      subscriptions: {
        subscribe_thread: [{ type: "thread_reset", threadId: "t-1", reason: "thread_missing", epoch: "ep-1" }],
      },
    });
    const coldErr = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(missingCold.socket);
          return yield* Effect.flip(Stream.runDrain(subscribeGoat2Thread(wire, { threadId: TID })));
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(coldErr).toBeInstanceOf(OrchestrationV2GetThreadProjectionError);

    // 2. thread_missing after live -> emits thread.deleted and terminates cleanly
    const missingLive = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 1 } },
          { type: "thread_reset", threadId: "t-1", reason: "thread_missing", epoch: "ep-2" },
        ],
      },
    });
    const liveItems = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(missingLive.socket);
          return yield* Stream.runCollect(subscribeGoat2Thread(wire, { threadId: TID }));
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    const itemsArr = Array.from(liveItems);
    expect(itemsArr.map((i) => i.kind)).toEqual(["snapshot", "synchronized", "event"]);
    expect(itemsArr[2]).toMatchObject({ kind: "event", event: { type: "thread.deleted", threadId: "t-1" } });

    // 3. Subscription refusal -> OrchestrationV2GetThreadProjectionError
    const refused = makeHostDouble({
      subscriptions: {
        subscribe_thread: [{ type: "error", code: "denied", message: "forbidden" }],
      },
    });
    const subErr = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(refused.socket);
          return yield* Effect.flip(Stream.runDrain(subscribeGoat2Thread(wire, { threadId: TID })));
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(subErr).toBeInstanceOf(OrchestrationV2GetThreadProjectionError);

    // 4. Wire drop -> propagates Goat2WireClosedError
    const dropHost = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 1 } },
        ],
      },
    });
    const dropErr = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(dropHost.socket);
          const ready = yield* Queue.unbounded<void>();
          const fiber = yield* Effect.forkChild(
            Effect.flip(
              Stream.runForEach(subscribeGoat2Thread(wire, { threadId: TID }), (item) =>
                item.kind === "synchronized" ? Queue.offer(ready, undefined) : Effect.void,
              ),
            ),
          );
          yield* Queue.take(ready);
          dropHost.drop(4001, "network lost");
          return yield* Fiber.join(fiber);
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(dropErr).toBeInstanceOf(Goat2WireClosedError);
    expect(dropErr).toMatchObject({ code: 4001, reason: "network lost" });
  });

  it("readGoat2ThreadPage clamps limit to 1..256 and merges older lines into state and projection", async () => {
    const older = line(2, {
      type: "item.completed",
      runId: "run-0",
      item: { ...baseItem("m-old", 0, "run-0"), type: "assistant_message", messageId: "m-old", text: "From page", streaming: false },
      engineLocator: null,
      v: 1,
      seq: 2,
      at: AT,
    });
    const host = makeHostDouble({
      read: (frame) =>
        frame.type === "read_page"
          ? { type: "page", reqId: frame.reqId, threadId: frame.threadId, lines: [createdLine(1), older], hasMore: true }
          : undefined,
    });

    const initial = applyThreadEvent(emptyThreadState("t-1"), {
      type: "thread_event",
      subId: "s",
      threadId: "t-1",
      line: line(5, {
        type: "item.completed",
        runId: "run-1",
        item: { ...baseItem("m-new", 1, "run-1"), type: "assistant_message", messageId: "m-new", text: "Newer", streaming: false },
        engineLocator: null,
        v: 1,
        seq: 5,
        at: AT2,
      }),
    });

    const result = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          return yield* readGoat2ThreadPage(wire, initial, { limit: 999 });
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(host.sent.find((f) => f.type === "read_page")).toMatchObject({ threadId: "t-1", before: 5, limit: 256 });
    expect(result.hasMore).toBe(true);
    expect(result.state.hasOlder).toBe(true);
    expect(result.state.lines.map((l) => l.seq)).toEqual([1, 2, 5]);
    expect(result.projection.turnItems.map((i) => i.id)).toEqual(["m-old", "m-new"]);
  });
});
