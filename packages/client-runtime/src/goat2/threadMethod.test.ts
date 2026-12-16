import { describe, expect, it } from "@effect/vitest";
import {
  EnvironmentId,
  ORCHESTRATION_V2_WS_METHODS,
  OrchestrationV2GetThreadProjectionError,
  ThreadId,
  type OrchestrationV2ThreadStreamItem,
} from "@goat2/contracts";
import type { LogLine, ThreadCard, TurnItem } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import { applyOrchestrationV2ProjectionEvent } from "../state/orchestrationV2Projection.ts";
import { hasMissingPendingRequestCard } from "../state/threadPendingRequestCache.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { subscribeGoat2ProviderUpdates } from "./providersConfig.ts";
import { presentRunStartHold, presentRunStop } from "../state/threadExecution.ts";
import { getGoat2AttachmentThread, getGoat2ThreadCard, recordGoat2ThreadCard } from "./threadRegistry.ts";
import { createGoat2AssetUrl } from "./mediaMethods.ts";
import { threadSupportsProviderHandoff } from "../state/threadWorkflows.ts";
import { registerGoat2Methods } from "./shellMethod.ts";
import {
  clearDefaultGoat2ThreadCursorStoreForTests,
  createGoat2ThreadCursorStore,
  DEFAULT_THREAD_PAGE_LIMIT,
  GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD,
  loadEarlierGoat2ThreadHistory,
  MAX_EXPANDED_THREAD_LINES,
  MAX_IN_MEMORY_THREAD_LINES,
  readGoat2ThreadPage,
  setDefaultGoat2ThreadCursorPersistence,
  subscribeGoat2Thread,
  TEXT_APPEND_BATCH_MS,
  type Goat2ThreadBaseline,
} from "./threadMethod.ts";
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
  it("opens and resumes same-id threads independently and routes remote history", async () => {
    const cursorStore = createGoat2ThreadCursorStore();
    const remoteId = ThreadId.make("goat2-remote:peer-1:t-1");
    const machine = { nodeId: "peer-1", name: "Peer" };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: (frame) => [
          { type: "thread_event", threadId: "t-1", ...(frame.machine ? { machine } : {}), line: createdLine(1) },
          { type: "thread_event", threadId: "t-1", ...(frame.machine ? { machine } : {}), line: line(2, { type: "item.completed", runId: "run-1", item: { ...baseItem("answer"), type: "assistant_message", messageId: "answer", text: "Hello", streaming: false }, engineLocator: null, v: 1, seq: 2, at: AT }) },
          { type: "thread_caught_up", threadId: "t-1", ...(frame.machine ? { machine } : {}), cursor: { epoch: frame.machine ? "remote" : "local", seq: 2 } },
        ],
      },
      read: (frame) => frame.type === "read_page"
        ? { type: "page", reqId: frame.reqId, threadId: frame.threadId, machine, lines: [], hasMore: false }
        : undefined,
    });
    const snapshots = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const local = yield* Stream.runCollect(Stream.take(subscribeGoat2Thread(wire, { threadId: TID }, { cursorStore }), 2));
      const remote = yield* Stream.runCollect(Stream.take(subscribeGoat2Thread(wire, { threadId: remoteId }, { cursorStore }), 2));
      const page = yield* readGoat2ThreadPage(wire, emptyThreadState(remoteId), { before: 2 });
      return { local: Array.from(local), remote: Array.from(remote), page };
    })));
    expect(snapshots.remote[0]).toMatchObject({ kind: "snapshot", projection: { thread: { id: remoteId, projectId: "goat2-remote:peer-1:proj-1" } } });
    if (snapshots.remote[0]?.kind !== "snapshot") throw new Error("missing remote snapshot");
    expect(snapshots.remote[0].projection.turnItems).toEqual(expect.arrayContaining([expect.objectContaining({ id: "answer", threadId: remoteId })]));
    expect(snapshots.page.state.threadId).toBe(remoteId);
    expect(host.sent.find((f) => f.type === "read_page")).toMatchObject({ threadId: "t-1", machine: { nodeId: "peer-1" } });
    expect(cursorStore.get("machine", TID)?.cursor.epoch).toBe("local");
    expect(cursorStore.get("machine", remoteId)?.cursor.epoch).toBe("remote");
    const snapshot = snapshots.remote[0];
    if (snapshot?.kind !== "snapshot") throw new Error("missing remote snapshot");
    const resumedHost = makeHostDouble({ subscriptions: { subscribe_thread: [{ type: "thread_caught_up", threadId: "t-1", machine, cursor: { epoch: "remote", seq: 2 } }] } });
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(resumedHost.socket);
      yield* Stream.runCollect(Stream.take(subscribeGoat2Thread(wire, { threadId: remoteId, afterSequence: snapshot.snapshotSequence }, { cursorStore }), 1));
    })));
    expect(resumedHost.sent.find((f) => f.type === "subscribe_thread")).toMatchObject({ threadId: "t-1", machine: { nodeId: "peer-1" }, after: { epoch: "remote", seq: 2 } });
  });

  it("advances past skipped branch events when the first readable seq is above 1", async () => {
    const input = (seq: number): LogLine => ({
      v: 1, seq, at: AT, type: "input.accepted", inputId: `i${seq}`, from: { kind: "user" },
      mode: "followup", text: "hello", clientRequestId: `c${seq}`,
    });
    const host = makeHostDouble({
      subscriptions: { subscribe_thread: [
        { type: "thread_event", threadId: TID, line: input(5) },
        { type: "thread_event", threadId: TID, line: {
          v: 1, seq: 20, at: AT, type: "branch.switched", activeHeadRunId: null, executionMode: "fresh_root",
        } },
        { type: "thread_event", threadId: TID, line: input(21) },
        { type: "thread_caught_up", threadId: TID, cursor: { epoch: "e", seq: 21 } },
      ] },
      read: (frame) => frame.type === "read_page" ? {
        type: "page", reqId: frame.reqId, threadId: TID,
        lines: frame.before === 5 ? [input(3)] : [], hasMore: frame.before === 20,
      } : undefined,
    });
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const queue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
      yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Thread(wire, { threadId: TID, acceptBoundedSnapshot: true }), (item) => Queue.offer(queue, item)));
      expect(yield* Queue.take(queue)).toMatchObject({ historyCursor: "goat2:before:5" });
      expect(yield* Queue.take(queue)).toMatchObject({ kind: "synchronized" });
      expect(yield* loadEarlierGoat2ThreadHistory(wire, { threadId: TID })).toEqual({ _tag: "loaded" });
      expect(yield* Queue.take(queue)).toMatchObject({ historyCursor: "goat2:before:20" });
      expect(yield* loadEarlierGoat2ThreadHistory(wire, { threadId: TID })).toEqual({ _tag: "loaded" });
      expect(yield* Queue.take(queue)).toMatchObject({ hasMoreHistory: false, historyCursor: null });
    })));
  });

  it("loads earlier remote history on the active subscription", async () => {
    const remoteId = ThreadId.make("goat2-remote:peer-1:t-1");
    const machine = { nodeId: "peer-1", name: "Peer" };
    const host = makeHostDouble({
      subscriptions: { subscribe_thread: [
        { type: "thread_event", threadId: "t-1", machine, line: line(2, { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "hello", clientRequestId: "c-1", v: 1, seq: 2, at: AT }) },
        { type: "thread_caught_up", threadId: "t-1", machine, cursor: { epoch: "remote", seq: 2 } },
      ] },
      read: (frame) => frame.type === "read_page"
        ? { type: "page", reqId: frame.reqId, threadId: "t-1", machine, lines: [createdLine(1)], hasMore: false }
        : undefined,
    });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const queue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
      yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Thread(wire, { threadId: remoteId, acceptBoundedSnapshot: true }), (item) => Queue.offer(queue, item)));
      yield* Queue.take(queue);
      yield* Queue.take(queue);
      return yield* loadEarlierGoat2ThreadHistory(wire, { threadId: remoteId });
    })));
    expect(result).toEqual({ _tag: "loaded" });
    expect(host.sent.find((frame) => frame.type === "read_page")).toMatchObject({ threadId: "t-1", machine: { nodeId: "peer-1" }, before: 2 });
  });

  it("resyncs a remote streaming gap through its subscription", async () => {
    const remoteId = ThreadId.make("goat2-remote:peer-1:t-1");
    const machine = { nodeId: "peer-1", name: "Peer" };
    let reportResync: (value: unknown) => void = () => {};
    const resync = new Promise<unknown>((resolve) => { reportResync = resolve; });
    const host = makeHostDouble({
      subscriptions: { subscribe_thread: [
        { type: "thread_event", threadId: "t-1", machine, line: createdLine(1) },
        { type: "thread_caught_up", threadId: "t-1", machine, cursor: { epoch: "remote", seq: 1 } },
      ] },
      onSend: (frame) => { if (frame.type === "resync_item") reportResync(frame); },
    });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const queue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
      yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Thread(wire, { threadId: remoteId }), (item) => Queue.offer(queue, item)));
      yield* Queue.take(queue);
      yield* Queue.take(queue);
      const sub = host.sent.find((frame) => frame.type === "subscribe_thread");
      if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscription");
      host.push({ type: "text_append", subId: sub.subId, threadId: "t-1", machine, itemId: "i", offset: 7, text: "gap" });
      return { frame: yield* Effect.promise(() => resync), subId: sub.subId };
    })));
    expect(result.frame).toMatchObject({ type: "resync_item", subId: result.subId, itemId: "i" });
  });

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

          // workspace_preparation emits an error turn item; unknown item_started produces no emission; reset re-buffers until caught_up
          host.push({
            type: "item_started",
            subId: sub.subId,
            threadId: "t-1",
            item: { ...baseItem("wp-1", 5, "run-2"), type: "workspace_preparation", error: "err", canRetry: true, log: null },
          });
          const wpEvt = yield* Queue.take(q);
          host.push({
            type: "item_started",
            subId: sub.subId,
            threadId: "t-1",
            item: { ...baseItem("unk-1", 6, "run-2"), type: "future_widget" as never } as unknown as TurnItem,
          });
          host.push({ type: "thread_reset", subId: sub.subId, threadId: "t-1", reason: "epoch_changed", epoch: "ep-2" });
          host.push({ type: "thread_event", subId: sub.subId, threadId: "t-1", line: createdLine(1) });
          host.push({ type: "thread_caught_up", subId: sub.subId, threadId: "t-1", cursor: { epoch: "ep-2", seq: 1 } });
          const resetSnap = yield* Queue.take(q);
          const resetSync = yield* Queue.take(q);

          yield* Fiber.interrupt(fiber);
          return {
            snap, sync, run2Snap, cmdStarted, cmdOut, stream1, msg1, stream2, msg2,
            reasoningEvt, planEvt, ansDone, ansMsgDone, wpEvt, resetSnap, resetSync, sent: host.sent,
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
    // screen_cell is projected as a dynamic_tool turn item
    expect(res.snap.projection.turnItems.find((i) => i.id === "sc-1")).toMatchObject({
      type: "dynamic_tool",
      toolName: "screen_run",
    });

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
    expect(subErr).toMatchObject({ cause: { code: "denied" } });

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

  it("paginates earlier history via loadEarlierGoat2ThreadHistory past 600 lines with single in-flight guard, historyExpanded flag, reset discard, and error recovery", async () => {
    const makeMsgLine = (seq: number, text = `msg-${seq}`): LogLine =>
      line(seq, {
        type: "item.completed",
        runId: "run-1",
        item: { ...baseItem(`m-${seq}`, seq, "run-1"), type: "assistant_message", messageId: `m-${seq}`, text, streaming: false },
        engineLocator: null,
        v: 1,
        seq,
        at: AT,
      });

    // 1. Single in-flight guard (busy) + 100-line pagination past 600-line live cap + historyExpanded: true + session Proxy method
    const initialLines: Array<LogLine> = [];
    for (let s = 201; s <= 750; s++) initialLines.push(makeMsgLine(s)); // 550 lines

    let pendingReqId: string | null = null;
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          ...initialLines.map((l) => ({ type: "thread_event" as const, threadId: "t-1", line: l })),
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 750 } },
        ],
      },
      read: (frame) => {
        if (frame.type === "read_page") {
          pendingReqId = frame.reqId;
          return undefined; // hold pending to test concurrent busy
        }
        return undefined;
      },
    });

    const pageRes = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const target = new Goat2PenConnectionTarget({
            environmentId: EnvironmentId.make("machine"),
            label: "Machine",
            connectionId: "pen",
            nodeId: "node",
            noisePub: "key",
            relays: [],
            phoneKeyRef: "ref",
          });
          const prepared: PreparedConnection = {
            environmentId: target.environmentId,
            label: target.label,
            target,
            httpBaseUrl: "http://pen.invalid",
            socketUrl: "ws://pen.invalid/ws",
            httpAuthorization: null,
          };
          const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const subFiber = yield* Effect.forkChild(
            Stream.runForEach(
              session.client[ORCHESTRATION_V2_WS_METHODS.subscribeThread]({ threadId: TID, acceptBoundedSnapshot: true }),
              (item) => Queue.offer(q, item),
            ),
          );

          const snap1 = yield* Queue.take(q);
          const sync1 = yield* Queue.take(q);

          // Start first loadEarlier via session.client Proxy -> requests full 100-line page past 600 live cap!
          const loadFn = (session.client as unknown as Record<string, (i: unknown) => Effect.Effect<unknown>>)[
            GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD
          ];
          if (!loadFn) throw new Error("missing loadEarlier method on session client");
          const firstLoadFiber = yield* Effect.forkChild(loadFn({ threadId: "t-1", limit: DEFAULT_THREAD_PAGE_LIMIT }));
          yield* Effect.yieldNow;
          yield* Effect.yieldNow;

          // Concurrent second call must return busy immediately without sending another read_page.
          const secondResult = yield* loadFn({ threadId: "t-1" });

          const readFramesBefore = host.sent.filter((f) => f.type === "read_page");
          // Fulfill first read_page with 100 lines (seq 101..200) -> brings total to 650 (> 600)!
          const pageLines: Array<LogLine> = [];
          for (let s = 101; s <= 200; s++) pageLines.push(makeMsgLine(s));
          if (pendingReqId === null) throw new Error("expected pending read_page reqId");
          host.push({ type: "page", reqId: pendingReqId, threadId: "t-1", lines: pageLines, hasMore: true });

          const firstResult = yield* Fiber.join(firstLoadFiber);
          const snap2 = yield* Queue.take(q);

          // Fulfill second read_page reaching seq 1 with hasMore: false -> next loadEarlier returns noop.
          const secondLoadFiber = yield* Effect.forkChild(loadFn({ threadId: "t-1", limit: DEFAULT_THREAD_PAGE_LIMIT }));
          yield* Effect.yieldNow;
          yield* Effect.yieldNow;
          const earliestLines: Array<LogLine> = [];
          for (let s = 1; s <= 100; s++) earliestLines.push(makeMsgLine(s));
          host.push({ type: "page", reqId: pendingReqId, threadId: "t-1", lines: earliestLines, hasMore: false });
          const earliestResult = yield* Fiber.join(secondLoadFiber);
          const snap3 = yield* Queue.take(q);

          const cappedResult = yield* loadFn({ threadId: "t-1" });

          yield* Fiber.interrupt(subFiber);
          return { snap1, sync1, firstResult, secondResult, earliestResult, cappedResult, snap2, snap3, readFramesBefore, readFramesAfter: host.sent.filter((f) => f.type === "read_page") };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(MAX_EXPANDED_THREAD_LINES).toBe(6_000);
    expect(pageRes.snap1).toMatchObject({ kind: "snapshot", hasMoreHistory: true, historyCursor: "goat2:before:201" });
    expect(pageRes.sync1.kind).toBe("synchronized");
    expect(pageRes.secondResult).toEqual({ _tag: "busy" });
    expect(pageRes.readFramesBefore).toHaveLength(1);
    expect(pageRes.readFramesBefore[0]).toMatchObject({ type: "read_page", threadId: "t-1", before: 201, limit: DEFAULT_THREAD_PAGE_LIMIT });
    expect(pageRes.firstResult).toEqual({ _tag: "loaded" });
    expect(pageRes.snap2).toMatchObject({ kind: "snapshot", hasMoreHistory: true, historyCursor: "goat2:before:101", historyExpanded: true });
    if (pageRes.snap1.kind === "snapshot" && pageRes.snap2.kind === "snapshot") {
      expect(pageRes.snap2.snapshotSequence).toBeGreaterThan(pageRes.snap1.snapshotSequence);
      expect(pageRes.snap2.projection.turnItems).toHaveLength(650);
    }
    expect(pageRes.earliestResult).toEqual({ _tag: "loaded" });
    expect(pageRes.snap3).toMatchObject({ kind: "snapshot", hasMoreHistory: false, historyCursor: null, historyExpanded: true });
    if (pageRes.snap3.kind === "snapshot") {
      expect(pageRes.snap3.projection.turnItems).toHaveLength(750);
    }
    expect(pageRes.cappedResult).toEqual({ _tag: "noop" });
    expect(pageRes.readFramesAfter).toHaveLength(2);

    // 2. thread_reset during in-flight read_page discards stale page & error recovery releases lock
    let pendingReq2: string | null = null;
    let failNextRead = true;
    const resetHost = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: makeMsgLine(200) },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 200 } },
        ],
      },
      read: (frame) => {
        if (frame.type !== "read_page") return undefined;
        if (failNextRead) {
          failNextRead = false;
          return { type: "error", reqId: frame.reqId, code: "busy", message: "try again" };
        }
        pendingReq2 = frame.reqId;
        return undefined;
      },
    });

    const resetRes = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(resetHost.socket);
          const cursorStore = createGoat2ThreadCursorStore();
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(
              subscribeGoat2Thread(wire, { threadId: TID, acceptBoundedSnapshot: true }, { cursorStore }),
              (item) => Queue.offer(q, item),
            ),
          );
          yield* Queue.take(q);
          yield* Queue.take(q);
          const sub = resetHost.sent.find((f) => f.type === "subscribe_thread");
          if (!sub || sub.type !== "subscribe_thread") throw new Error("missing sub");

          // Error returns { _tag: "error", message } and releases lock
          const errResult = yield* loadEarlierGoat2ThreadHistory(wire, { threadId: "t-1" });

          // Next call succeeds in issuing read_page; while in flight, thread_reset arrives
          const staleFiber = yield* Effect.forkChild(loadEarlierGoat2ThreadHistory(wire, { threadId: "t-1" }));
          yield* Effect.yieldNow;
          yield* Effect.yieldNow;
          resetHost.push({ type: "thread_reset", subId: sub.subId, threadId: "t-1", reason: "epoch_changed", epoch: "ep-2" });
          resetHost.push({ type: "thread_event", subId: sub.subId, threadId: "t-1", line: createdLine(1) });
          resetHost.push({ type: "thread_caught_up", subId: sub.subId, threadId: "t-1", cursor: { epoch: "ep-2", seq: 1 } });
          const resetSnap = yield* Queue.take(q);
          const resetSync = yield* Queue.take(q);
          if (pendingReq2 === null) throw new Error("expected pendingReq2");
          // Push stale page response after reset
          resetHost.push({ type: "page", reqId: pendingReq2, threadId: "t-1", lines: [makeMsgLine(100)], hasMore: false });
          const staleResult = yield* Fiber.join(staleFiber);

          yield* Fiber.interrupt(fiber);
          return { errResult, staleResult, resetSnap, resetSync };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(resetRes.errResult).toEqual({ _tag: "error", message: "try again" });
    expect(resetRes.staleResult).toEqual({ _tag: "noop" });
    expect(resetRes.resetSnap).toMatchObject({ kind: "snapshot", hasMoreHistory: false, historyCursor: null });
    expect(resetRes.resetSync.kind).toBe("synchronized");
  });

  it("resumes subscribe_thread with saved cursor (zero re-download, delta catch-up, and thread_reset fallback)", async () => {
    const cursorStore = createGoat2ThreadCursorStore();
    const msg = (seq: number, text: string): LogLine =>
      line(seq, {
        type: "item.completed",
        runId: "run-1",
        item: { ...baseItem(`m-${seq}`, seq, "run-1"), type: "assistant_message", messageId: `m-${seq}`, text, streaming: false },
        engineLocator: null,
        v: 1,
        seq,
        at: AT,
      });

    // 1. Cold open
    const host1 = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          { type: "thread_event", threadId: "t-1", line: msg(2, "first") },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 2 } },
        ],
      },
    });
    const coldItems = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host1.socket);
          return yield* Stream.runCollect(
            Stream.take(subscribeGoat2Thread(wire, { threadId: TID }, { cursorStore }), 2),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    const coldSnap = Array.from(coldItems)[0];
    if (coldSnap?.kind !== "snapshot") throw new Error("expected cold snapshot");
    const seqAfterCold = coldSnap.snapshotSequence;

    // 2. Reconnect with afterSequence === seqAfterCold and ZERO missed events -> ONLY synchronized!
    const host2 = makeHostDouble({
      subscriptions: {
        subscribe_thread: (frame) => {
          expect(frame.after).toEqual({ epoch: "ep-1", seq: 2 });
          return [{ type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 2 } }];
        },
      },
    });
    const cleanResume = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host2.socket);
          return yield* Stream.runCollect(
            Stream.take(subscribeGoat2Thread(wire, { threadId: TID, afterSequence: seqAfterCold }, { cursorStore }), 1),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(Array.from(cleanResume)).toEqual([{ kind: "synchronized" }]);

    // 3. Reconnect with missed delta event -> ONE updated snapshot (> afterSequence) + synchronized!
    const host3 = makeHostDouble({
      subscriptions: {
        subscribe_thread: (frame) => {
          expect(frame.after).toEqual({ epoch: "ep-1", seq: 2 });
          return [
            { type: "thread_event", threadId: "t-1", line: msg(3, "missed-while-offline") },
            { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 3 } },
          ];
        },
      },
    });
    const deltaResume = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host3.socket);
          return yield* Stream.runCollect(
            Stream.take(subscribeGoat2Thread(wire, { threadId: TID, afterSequence: seqAfterCold }, { cursorStore }), 2),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    const [deltaSnap, deltaSync] = Array.from(deltaResume);
    expect(deltaSnap?.kind).toBe("snapshot");
    expect(deltaSync?.kind).toBe("synchronized");
    if (deltaSnap?.kind !== "snapshot") throw new Error("expected delta snapshot");
    expect(deltaSnap.snapshotSequence).toBeGreaterThan(seqAfterCold);
    expect(deltaSnap.projection.turnItems.map((i) => i.id)).toEqual(["m-2", "m-3"]);

    // 4. Host signals thread_reset (too_far_behind / invalid_cursor / epoch_changed) -> full snapshot fallback
    for (const reason of ["epoch_changed", "invalid_cursor", "too_far_behind"] as const) {
      const resetSeq = cursorStore.get("machine", "t-1")?.lastSequence;
      const hostReset = makeHostDouble({
        subscriptions: {
          subscribe_thread: (frame) => {
            expect(frame.after).not.toBeNull();
            return [
              { type: "thread_reset", threadId: "t-1", reason, epoch: `ep-${reason}` },
              { type: "thread_event", threadId: "t-1", line: createdLine(1) },
              { type: "thread_event", threadId: "t-1", line: msg(2, `fresh-${reason}`) },
              { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: `ep-${reason}`, seq: 2 } },
            ];
          },
        },
      });
      const resetItems = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(hostReset.socket);
            return yield* Stream.runCollect(
              Stream.take(
                subscribeGoat2Thread(
                  wire,
                  { threadId: TID, ...(resetSeq !== undefined ? { afterSequence: resetSeq } : {}) },
                  { cursorStore },
                ),
                2,
              ),
            );
          }),
        ).pipe(Effect.timeout("10 seconds")),
      );
      const [rSnap, rSync] = Array.from(resetItems);
      expect(rSnap?.kind).toBe("snapshot");
      expect(rSync?.kind).toBe("synchronized");
      if (rSnap?.kind === "snapshot") {
        expect(rSnap.projection.turnItems).toHaveLength(1);
        expect(rSnap.projection.turnItems[0]).toMatchObject({ text: `fresh-${reason}` });
      }
    }
  });

  it("always backfills empty or content-less checkpoint tail snapshots even with acceptBoundedSnapshot: true, and fails on read_page error", async () => {
    const olderMsg = line(249, {
      type: "item.completed",
      runId: "run-9",
      item: { ...baseItem("m-249", 0, "run-9"), type: "assistant_message", messageId: "m-249", text: "Recovered history", streaming: false },
      engineLocator: null,
      v: 1,
      seq: 249,
      at: AT2,
    });
    const emptyCheckpoint = line(250, {
      type: "checkpoint",
      card: card(250),
      fold: {
        activeRunId: null,
        activeRunInputIds: [],
        activeRunReachedEngine: false,
        queuedInputs: [],
        heldInputs: [],
        openRequests: [],
        runningChildIds: [],
        lastRunOutcome: "completed",
        counters: { runs: 9, items: 50, inputs: 9 },
      },
      v: 1,
      seq: 250,
      at: AT2,
    });

    // Case A: Empty lines, cursor.seq = 250, acceptBoundedSnapshot: true -> MUST issue read_page(before: 251, limit: 100)
    const emptyHost = makeHostDouble({
      subscriptions: {
        subscribe_thread: [{ type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 250 } }],
      },
      read: (frame) =>
        frame.type === "read_page"
          ? { type: "page", reqId: frame.reqId, threadId: frame.threadId, lines: [olderMsg], hasMore: true }
          : undefined,
    });
    const emptyItems = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(emptyHost.socket);
          return yield* Stream.runCollect(
            Stream.take(subscribeGoat2Thread(wire, { threadId: TID, acceptBoundedSnapshot: true }), 2),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    const [emptySnap, emptySync] = Array.from(emptyItems);
    expect(emptyHost.sent.find((f) => f.type === "read_page")).toMatchObject({ before: 251, limit: DEFAULT_THREAD_PAGE_LIMIT });
    expect(emptySnap).toMatchObject({ kind: "snapshot", hasMoreHistory: true, historyCursor: "goat2:before:249" });
    expect(emptySync?.kind).toBe("synchronized");
    if (emptySnap?.kind === "snapshot") {
      expect(emptySnap.projection.turnItems.map((i) => i.id)).toEqual(["m-249"]);
    }

    // Case A failure: read_page error MUST fail stream with OrchestrationV2GetThreadProjectionError (never blank synced!)
    const emptyFailHost = makeHostDouble({
      subscriptions: {
        subscribe_thread: [{ type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 250 } }],
      },
      read: (frame) =>
        frame.type === "read_page"
          ? { type: "error", reqId: frame.reqId, code: "io_error", message: "disk unavailable" }
          : undefined,
    });
    const emptyErr = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(emptyFailHost.socket);
          return yield* Effect.flip(Stream.runDrain(subscribeGoat2Thread(wire, { threadId: TID, acceptBoundedSnapshot: true })));
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(emptyErr).toBeInstanceOf(OrchestrationV2GetThreadProjectionError);

    // Case B: Content-less checkpoint (openRequests: [], seq: 250), acceptBoundedSnapshot: true -> MUST issue read_page(before: 250, limit: 100)
    const cpHost = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: emptyCheckpoint },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 250 } },
        ],
      },
      read: (frame) =>
        frame.type === "read_page"
          ? { type: "page", reqId: frame.reqId, threadId: frame.threadId, lines: [olderMsg], hasMore: true }
          : undefined,
    });
    const cpItems = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(cpHost.socket);
          return yield* Stream.runCollect(
            Stream.take(subscribeGoat2Thread(wire, { threadId: TID, acceptBoundedSnapshot: true }), 2),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(cpHost.sent.find((f) => f.type === "read_page")).toMatchObject({ before: 250, limit: DEFAULT_THREAD_PAGE_LIMIT });
    const cpSnap = Array.from(cpItems)[0];
    if (cpSnap?.kind !== "snapshot") throw new Error("expected snapshot");
    expect(cpSnap.projection.turnItems.map((i) => i.id)).toEqual(["m-249"]);

    // Case B failure: read_page error when checkpoint has no visible content -> MUST fail stream!
    const cpFailHost = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: emptyCheckpoint },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 250 } },
        ],
      },
      read: (frame) =>
        frame.type === "read_page"
          ? { type: "error", reqId: frame.reqId, code: "compacted", message: "missing segment" }
          : undefined,
    });
    const cpErr = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(cpFailHost.socket);
          return yield* Effect.flip(Stream.runDrain(subscribeGoat2Thread(wire, { threadId: TID, acceptBoundedSnapshot: true })));
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(cpErr).toBeInstanceOf(OrchestrationV2GetThreadProjectionError);
  });

  it("batches rapid text_append chunks over 100ms, flushes synchronously before item.completed, and sends resync_item immediately on gap", async () => {
    expect(TEXT_APPEND_BATCH_MS).toBe(100);
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          { type: "thread_event", threadId: "t-1", line: line(2, { type: "run.started", runId: "run-1", inputIds: [], generation: 1, engineRef: null, v: 1, seq: 2, at: AT }) },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 2 } },
        ],
      },
    });

    const batchRes = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(subscribeGoat2Thread(wire, { threadId: TID }), (item) => Queue.offer(q, item)),
          );
          yield* Queue.take(q);
          yield* Queue.take(q);
          const sub = host.sent.find((f) => f.type === "subscribe_thread");
          if (!sub || sub.type !== "subscribe_thread") throw new Error("missing sub");

          // Push 20 rapid chunks for ans-1 -> must coalesce into 1 turn-item.updated + 1 message.updated
          for (let i = 0; i < 20; i++) {
            host.push({
              type: "text_append",
              subId: sub.subId,
              threadId: "t-1",
              itemId: "ans-1",
              offset: i,
              text: String(i % 10),
            });
          }
          const coalescedItem = yield* Queue.take(q);
          const coalescedMsg = yield* Queue.take(q);

          // Gap triggers immediate resync_item before 100ms timer
          host.push({
            type: "text_append",
            subId: sub.subId,
            threadId: "t-1",
            itemId: "ans-1",
            offset: 999,
            text: "gap",
          });
          yield* Effect.yieldNow;
          const resyncImmediate = host.sent.some((f) => f.type === "resync_item" && f.itemId === "ans-1");

          // Push reasoning chunk + ans-1 chunk, then immediately complete ans-1:
          // reasoning MUST flush synchronously before ans-1's item.completed, and ans-1 must NOT emit a redundant streaming update!
          host.push({
            type: "text_append",
            subId: sub.subId,
            threadId: "t-1",
            itemId: "r-1",
            streamKind: "reasoning_text",
            offset: 0,
            text: "thought",
          });
          host.push({
            type: "text_append",
            subId: sub.subId,
            threadId: "t-1",
            itemId: "ans-1",
            offset: 20,
            text: "!",
          });
          host.push({
            type: "thread_event",
            subId: sub.subId,
            threadId: "t-1",
            line: line(3, {
              type: "item.completed",
              runId: "run-1",
              item: { ...baseItem("ans-1", 1, "run-1"), type: "assistant_message", messageId: "ans-1", text: "final answer", streaming: false },
              engineLocator: null,
              v: 1,
              seq: 3,
              at: AT2,
            }),
          });
          const flushedReasoning = yield* Queue.take(q);
          const completedItem = yield* Queue.take(q);
          const completedMsg = yield* Queue.take(q);

          yield* Fiber.interrupt(fiber);
          return { coalescedItem, coalescedMsg, resyncImmediate, flushedReasoning, completedItem, completedMsg };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(batchRes.coalescedItem).toMatchObject({
      kind: "event",
      event: { type: "turn-item.updated", payload: { type: "assistant_message", text: "01234567890123456789", streaming: true } },
    });
    expect(batchRes.coalescedMsg).toMatchObject({
      kind: "event",
      event: { type: "message.updated", payload: { text: "01234567890123456789", streaming: true } },
    });
    expect(batchRes.resyncImmediate).toBe(true);
    expect(batchRes.flushedReasoning).toMatchObject({
      kind: "event",
      event: { type: "turn-item.updated", payload: { type: "reasoning", text: "thought", streaming: true } },
    });
    expect(batchRes.completedItem).toMatchObject({
      kind: "event",
      event: { type: "turn-item.updated", payload: { type: "assistant_message", text: "final answer", streaming: false } },
    });
    expect(batchRes.completedMsg).toMatchObject({
      kind: "event",
      event: { type: "message.updated", payload: { text: "final answer", streaming: false } },
    });
  });

  it("caps thread cursor store with LRU eviction and guards against non-advancing read_page responses", async () => {
    const store = createGoat2ThreadCursorStore(2);
    const s1 = emptyThreadState("t-a");
    const s2 = emptyThreadState("t-b");
    const s3 = emptyThreadState("t-c");
    store.set("env", "t-a", { cursor: { epoch: "e", seq: 1 }, state: s1, lastSequence: 1 });
    store.set("env", "t-b", { cursor: { epoch: "e", seq: 2 }, state: s2, lastSequence: 2 });
    // Touch t-a so t-b becomes LRU
    expect(store.get("env", "t-a")?.lastSequence).toBe(1);
    store.set("env", "t-c", { cursor: { epoch: "e", seq: 3 }, state: s3, lastSequence: 3 });
    expect(store.get("env", "t-b")).toBeUndefined();
    expect(store.get("env", "t-a")?.lastSequence).toBe(1);
    expect(store.get("env", "t-c")?.lastSequence).toBe(3);

    // Stuck page (hasMore: true with no older lines) returns explicit error instead of infinite loop
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(10, {
              type: "item.completed",
              runId: "run-1",
              item: { ...baseItem("m-10", 0, "run-1"), type: "assistant_message", messageId: "m-10", text: "Tail", streaming: false },
              engineLocator: null,
              v: 1,
              seq: 10,
              at: AT2,
            }),
          },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 10 } },
        ],
      },
      read: (frame) =>
        frame.type === "read_page"
          ? { type: "page", reqId: frame.reqId, threadId: frame.threadId, lines: [], hasMore: true }
          : undefined,
    });
    const stuckRes = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(subscribeGoat2Thread(wire, { threadId: TID, acceptBoundedSnapshot: true }, { cursorStore: store }), (item) =>
              Queue.offer(q, item),
            ),
          );
          yield* Queue.take(q);
          yield* Queue.take(q);
          const r = yield* loadEarlierGoat2ThreadHistory(wire, { threadId: TID });
          yield* Fiber.interrupt(fiber);
          return r;
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(stuckRes).toEqual({ _tag: "error", message: "History did not advance." });
  });

  it("streams text_append in O(1) with deterministic ID+ordinal parity against projectGoat2Thread, and only sends persisted after with matching baseline", async () => {
    const { applyThreadCaughtUp, projectGoat2Thread } = await import("./threadProjection.ts");
    const persisted: Array<import("@goat2/contracts-rs").ThreadCursor | null> = [];
    const savedCursor: import("@goat2/contracts-rs").ThreadCursor = { epoch: "ep-persist", seq: 3 };

    const historyLines: ReadonlyArray<LogLine> = [
      createdLine(1),
      line(2, {
        type: "item.completed",
        runId: "run-0",
        item: { ...baseItem("prior-msg", 0, "run-0"), type: "assistant_message", messageId: "prior-msg", text: "Earlier history", streaming: false },
        engineLocator: null,
        v: 1,
        seq: 2,
        at: AT,
      }),
      line(3, { type: "run.started", runId: "run-1", inputIds: [], generation: 1, engineRef: null, v: 1, seq: 3, at: AT }),
    ];
    const deltaLine4 = line(4, {
      type: "item.completed",
      runId: "run-1",
      item: { ...baseItem("delta-msg", 1, "run-1"), type: "assistant_message", messageId: "delta-msg", text: "Missed while offline", streaming: false },
      engineLocator: null,
      v: 1,
      seq: 4,
      at: AT2,
    });
    const allLines = [...historyLines, deltaLine4];
    const realisticSubscribeThread = (
      frame: Extract<import("./frames.ts").ClientFrame, { type: "subscribe_thread" }>,
    ) => {
      const afterSeq = frame.after?.seq ?? 0;
      return [
        ...allLines
          .filter((l) => l.seq > afterSeq)
          .map((l) => ({ type: "thread_event" as const, threadId: "t-1", line: l })),
        { type: "thread_caught_up" as const, threadId: "t-1", cursor: { epoch: "ep-persist", seq: 4 } },
      ];
    };

    // 1. Cold start with empty baseline MUST send after: null even when loadCursor returns savedCursor (never truncate history!).
    const coldHost = makeHostDouble({ subscriptions: { subscribe_thread: realisticSubscribeThread } });
    const coldOutcome = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(coldHost.socket);
          const items = Array.from(
            yield* Stream.runCollect(
              Stream.take(
                subscribeGoat2Thread(
                  wire,
                  { threadId: TID, acceptBoundedSnapshot: true },
                  { cursorStore: createGoat2ThreadCursorStore(), loadCursor: async () => savedCursor },
                ),
                2,
              ),
            ),
          );
          return { sub: coldHost.sent.find((f) => f.type === "subscribe_thread"), items };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(coldOutcome.sub).toMatchObject({ type: "subscribe_thread", after: null });
    expect(coldOutcome.items[0]?.kind).toBe("snapshot");
    if (coldOutcome.items[0]?.kind === "snapshot") {
      expect(coldOutcome.items[0].projection.turnItems.map((i) => i.id)).toEqual(["prior-msg", "delta-msg"]);
    }

    // 2. Resume with matching restored initialState baseline sends after: savedCursor, merges delta without losing prior-msg,
    //    streams in O(1) (0 projectGoat2Thread calls), and matches projectGoat2Thread(state) IDs + ordinals exactly!
    let baselineState = emptyThreadState("t-1");
    for (const l of historyLines) {
      baselineState = applyThreadEvent(baselineState, { type: "thread_event", subId: "s", threadId: "t-1", line: l });
    }
    baselineState = applyThreadCaughtUp(baselineState, {
      type: "thread_caught_up",
      subId: "s",
      threadId: "t-1",
      cursor: savedCursor,
    });

    const store = createGoat2ThreadCursorStore();
    let projectCalls = 0;
    const host = makeHostDouble({ subscriptions: { subscribe_thread: realisticSubscribeThread } });

    const outcome = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(
              subscribeGoat2Thread(
                wire,
                { threadId: TID, acceptBoundedSnapshot: true },
                {
                  cursorStore: store,
                  textAppendBatchMs: 25,
                  initialState: { cursor: savedCursor, state: baselineState },
                  loadCursor: async () => savedCursor,
                  saveCursor: (_envId, _threadId, cursor) => {
                    persisted.push(cursor);
                  },
                  projectThread: (state) => {
                    projectCalls += 1;
                    return projectGoat2Thread(state);
                  },
                },
              ),
              (item) => Queue.offer(q, item),
            ),
          );
          const initSnap = yield* Queue.take(q);
          yield* Queue.take(q); // synchronized
          if (initSnap.kind !== "snapshot") throw new Error("expected snapshot");
          let streamedProjection = initSnap.projection;
          const callsBeforeStream = projectCalls;
          const sub = host.sent.find((f) => f.type === "subscribe_thread");
          if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscribe_thread");

          const applyEvt = (evt: OrchestrationV2ThreadStreamItem) => {
            if (evt.kind !== "event") return;
            const nextProj = applyOrchestrationV2ProjectionEvent(streamedProjection, evt.event);
            if (nextProj === null) throw new Error("unexpected null projection");
            streamedProjection = nextProj;
          };

          // Stream a pure toolOutput FIRST, then a pure assistant stream (same batch & subsequent batch):
          // incremental cache must match projectGoat2Thread's exact streaming-before-toolOutput ordinal ordering!
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-1", itemId: "cmd-stream", streamKind: "command_output", offset: 0, text: "line1\n" });
          const cmdEvt = yield* Queue.take(q);
          applyEvt(cmdEvt);

          let offset = 0;
          for (let i = 0; i < 10; i++) {
            const chunk = `tok${i} `;
            host.push({ type: "text_append", subId: sub.subId, threadId: "t-1", itemId: "stream-ans", offset, text: chunk });
            offset += chunk.length;
          }
          // Resequences stream-ans before cmd-stream without invoking projectGoat2Thread:
          const batch1Item = yield* Queue.take(q);
          const batch1Msg = yield* Queue.take(q);
          const cmdReseqEvt = yield* Queue.take(q);
          for (const evt of [batch1Item, batch1Msg, cmdReseqEvt]) applyEvt(evt);

          for (let i = 10; i < 20; i++) {
            const chunk = `tok${i} `;
            host.push({ type: "text_append", subId: sub.subId, threadId: "t-1", itemId: "stream-ans", offset, text: chunk });
            offset += chunk.length;
          }
          const batch2Item = yield* Queue.take(q);
          const batch2Msg = yield* Queue.take(q);
          for (const evt of [batch2Item, batch2Msg]) applyEvt(evt);
          const callsDuringStream = projectCalls - callsBeforeStream;

          // Compare streamed projection (while live streaming!) against fresh projectGoat2Thread(storeState):
          const summarize = (items: ReadonlyArray<{ readonly id: string; readonly ordinal: number }>) =>
            [...items]
              .sort((a, b) => a.ordinal - b.ordinal)
              .map((i) => ({ id: i.id, ordinal: i.ordinal }));
          const midState = store.get("machine", "t-1")?.state;
          if (midState === undefined) throw new Error("missing midState");
          const expectedMidProjection = projectGoat2Thread(midState);
          const midStreamedSummary = summarize(streamedProjection.turnItems);
          const midExpectedSummary = summarize(expectedMidProjection.turnItems);

          // Complete stream-ans and verify authoritative final state matches without duplicate rows.
          host.push({
            type: "thread_event",
            subId: sub.subId,
            threadId: "t-1",
            line: line(5, {
              type: "item.completed",
              runId: "run-1",
              item: {
                ...baseItem("stream-ans", 2, "run-1"),
                type: "assistant_message",
                messageId: "stream-ans",
                text: "Final authoritative text",
                streaming: false,
              },
              engineLocator: null,
              v: 1,
              seq: 5,
              at: AT2,
            }),
          });
          const completedItem = yield* Queue.take(q);
          const completedMsg = yield* Queue.take(q);
          for (const evt of [completedItem, completedMsg]) applyEvt(evt);
          const finalState = store.get("machine", "t-1")?.state;
          if (finalState === undefined) throw new Error("missing finalState");
          const expectedFinalProjection = projectGoat2Thread(finalState);

          yield* Fiber.interrupt(fiber);
          return {
            sub,
            initSnap,
            callsDuringStream,
            midStreamedSummary,
            midExpectedSummary,
            finalStreamedSummary: summarize(streamedProjection.turnItems),
            finalExpectedSummary: summarize(expectedFinalProjection.turnItems),
            finalCount: streamedProjection.turnItems.length,
            batch1Item,
            batch1Msg,
            batch2Item,
            batch2Msg,
            completedItem,
            completedMsg,
          };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(outcome.sub).toMatchObject({ type: "subscribe_thread", after: savedCursor });
    expect(outcome.initSnap.projection.turnItems.map((i) => i.id)).toEqual(["prior-msg", "delta-msg"]);
    expect(outcome.callsDuringStream).toBe(0);
    // Exact ID + ordinal equality between incremental streamed projection and authoritative projectGoat2Thread!
    expect(outcome.midStreamedSummary).toEqual(outcome.midExpectedSummary);
    expect(outcome.finalStreamedSummary).toEqual(outcome.finalExpectedSummary);
    expect(outcome.finalCount).toBe(outcome.finalExpectedSummary.length);
    expect(outcome.batch1Item).toMatchObject({
      kind: "event",
      event: { type: "turn-item.updated", payload: { id: "stream-ans", type: "assistant_message", streaming: true } },
    });
    expect(outcome.batch1Msg).toMatchObject({
      kind: "event",
      event: { type: "message.updated", payload: { streaming: true } },
    });
    expect(outcome.batch2Item).toMatchObject({
      kind: "event",
      event: {
        type: "turn-item.updated",
        payload: {
          id: "stream-ans",
          type: "assistant_message",
          text: Array.from({ length: 20 }, (_, i) => `tok${i} `).join(""),
          streaming: true,
        },
      },
    });
    expect(outcome.completedItem).toMatchObject({
      kind: "event",
      event: {
        type: "turn-item.updated",
        payload: { id: "stream-ans", type: "assistant_message", text: "Final authoritative text", streaming: false },
      },
    });
    expect(outcome.completedMsg).toMatchObject({
      kind: "event",
      event: { type: "message.updated", payload: { text: "Final authoritative text", streaming: false } },
    });
    expect(persisted.at(-1)).toEqual({ epoch: "ep-persist", seq: 5 });
  });

  it("persists and restores cold-start thread cursor + baseline through registerGoat2Methods default persistence, falling back safely on mismatch or missing baseline", async () => {
    const savedCursors = new Map<string, import("@goat2/contracts-rs").ThreadCursor>();
    const savedBaselines = new Map<string, Goat2ThreadBaseline>();
    const keyOf = (envId: string, threadId: string) => `${envId}:${threadId}`;
    const coldTid = ThreadId.make("t-cold-roundtrip");

    const allLines: ReadonlyArray<LogLine> = [
      createdLine(1),
      line(2, {
        type: "item.completed",
        runId: "run-1",
        item: {
          ...baseItem("prior-msg", 0, "run-1"),
          threadId: coldTid,
          type: "assistant_message",
          messageId: "prior-msg",
          text: "Saved before restart",
          streaming: false,
        },
        engineLocator: null,
        v: 1,
        seq: 2,
        at: AT,
      }),
      line(3, {
        type: "item.completed",
        runId: "run-2",
        item: {
          ...baseItem("delta-msg", 1, "run-2"),
          threadId: coldTid,
          type: "assistant_message",
          messageId: "delta-msg",
          text: "Arrived after restart",
          streaming: false,
        },
        engineLocator: null,
        v: 1,
        seq: 3,
        at: AT2,
      }),
    ];

    const makeDeltaHost = (linesAvailable: ReadonlyArray<LogLine>, caughtUpSeq: number) =>
      makeHostDouble({
        hello: {
          type: "phone_hello",
          hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
          environmentId: "env-cold-thread",
          label: "Cold Thread Host",
          phoneId: "abcdefghijklmnopqrstuvwxyz",
        },
        subscriptions: {
          subscribe_thread: (frame) => {
            const afterSeq = frame.after?.seq ?? 0;
            return [
              ...linesAvailable
                .filter((l) => l.seq > afterSeq)
                .map((l) => ({ type: "thread_event" as const, threadId: coldTid, line: l })),
              { type: "thread_caught_up" as const, threadId: coldTid, cursor: { epoch: "ep-cold", seq: caughtUpSeq } },
            ];
          },
        },
      });

    setDefaultGoat2ThreadCursorPersistence({
      loadCursor: (envId, threadId) => savedCursors.get(keyOf(envId, threadId)) ?? null,
      saveCursor: (envId, threadId, cursor) => {
        if (cursor === null) savedCursors.delete(keyOf(envId, threadId));
        else savedCursors.set(keyOf(envId, threadId), cursor);
      },
      loadBaseline: (envId, threadId) => savedBaselines.get(keyOf(envId, threadId)) ?? null,
      saveBaseline: (envId, threadId, baseline) => {
        if (baseline === null) savedBaselines.delete(keyOf(envId, threadId));
        else savedBaselines.set(keyOf(envId, threadId), baseline);
      },
    });

    try {
      const methods = registerGoat2Methods();

      // Session 1: subscribe via registerGoat2Methods() persists both cursor and baseline.
      const host1 = makeDeltaHost(allLines.slice(0, 2), 2);
      await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(host1.socket);
            yield* Stream.runCollect(
              Stream.take(
                methods[ORCHESTRATION_V2_WS_METHODS.subscribeThread](wire, {
                  threadId: coldTid,
                  acceptBoundedSnapshot: true,
                }),
                2,
              ),
            );
          }),
        ).pipe(Effect.timeout("10 seconds")),
      );
      expect(savedCursors.get(keyOf("env-cold-thread", coldTid))).toEqual({ epoch: "ep-cold", seq: 2 });
      expect(savedBaselines.get(keyOf("env-cold-thread", coldTid))?.cursor).toEqual({ epoch: "ep-cold", seq: 2 });

      // Simulate cold process restart by clearing the in-memory cursorStore.
      clearDefaultGoat2ThreadCursorStoreForTests();

      // Session 2: cold start via registerGoat2Methods() (no afterSequence, no explicit options!)
      // sends `after: { epoch: "ep-cold", seq: 2 }` and preserves prior-msg while merging delta-msg!
      const host2 = makeDeltaHost(allLines, 3);
      const session2 = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(host2.socket);
            const items = Array.from(
              yield* Stream.runCollect(
                Stream.take(
                  methods[ORCHESTRATION_V2_WS_METHODS.subscribeThread](wire, {
                    threadId: coldTid,
                    acceptBoundedSnapshot: true,
                  }),
                  2,
                ),
              ),
            );
            return { sub: host2.sent.find((f) => f.type === "subscribe_thread"), items };
          }),
        ).pipe(Effect.timeout("10 seconds")),
      );
      expect(session2.sub).toMatchObject({
        type: "subscribe_thread",
        threadId: coldTid,
        after: { epoch: "ep-cold", seq: 2 },
      });
      expect(session2.items[0]?.kind).toBe("snapshot");
      if (session2.items[0]?.kind === "snapshot") {
        expect(session2.items[0].projection.turnItems.map((i) => i.id)).toEqual(["prior-msg", "delta-msg"]);
      }

      // Mismatched cursor vs baseline falls back to after: null (full snapshot).
      savedCursors.set(keyOf("env-cold-thread", coldTid), { epoch: "ep-cold", seq: 99 });
      const hostMismatch = makeDeltaHost(allLines, 3);
      const mismatchOut = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(hostMismatch.socket);
            const items = Array.from(
              yield* Stream.runCollect(
                Stream.take(
                  methods[ORCHESTRATION_V2_WS_METHODS.subscribeThread](wire, {
                    threadId: coldTid,
                    acceptBoundedSnapshot: true,
                  }),
                  2,
                ),
              ),
            );
            return { sub: hostMismatch.sent.find((f) => f.type === "subscribe_thread"), items };
          }),
        ).pipe(Effect.timeout("10 seconds")),
      );
      expect(mismatchOut.sub).toMatchObject({ type: "subscribe_thread", after: null });
      if (mismatchOut.items[0]?.kind === "snapshot") {
        expect(mismatchOut.items[0].projection.turnItems.map((i) => i.id)).toEqual(["prior-msg", "delta-msg"]);
      }

      // Missing baseline falls back to after: null (full snapshot).
      savedBaselines.delete(keyOf("env-cold-thread", coldTid));
      const hostMissing = makeDeltaHost(allLines, 3);
      const missingOut = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(hostMissing.socket);
            const items = Array.from(
              yield* Stream.runCollect(
                Stream.take(
                  methods[ORCHESTRATION_V2_WS_METHODS.subscribeThread](wire, {
                    threadId: coldTid,
                    acceptBoundedSnapshot: true,
                  }),
                  2,
                ),
              ),
            );
            return { sub: hostMissing.sent.find((f) => f.type === "subscribe_thread"), items };
          }),
        ).pipe(Effect.timeout("10 seconds")),
      );
      expect(missingOut.sub).toMatchObject({ type: "subscribe_thread", after: null });
      if (missingOut.items[0]?.kind === "snapshot") {
        expect(missingOut.items[0].projection.turnItems.map((i) => i.id)).toEqual(["prior-msg", "delta-msg"]);
      }
    } finally {
      setDefaultGoat2ThreadCursorPersistence(null);
    }
  });

  it("sends compactWindow + acceptBatches and buffers thread_event_batch during replay + handles live batches and thread_reset", async () => {
    const batchLines1: LogLine[] = [
      line(1, {
        type: "thread.created",
        kind: "human",
        title: "Batched Thread",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "auto",
          cwd: "/repo/b",
        },
        followUpMode: "steer",
        v: 1,
        seq: 1,
        at: AT,
      }),
      line(2, {
        type: "item.completed",
        runId: "run-1",
        item: { ...baseItem("m-1", 1, "run-1"), type: "assistant_message", messageId: "m-1", text: "first", streaming: false },
        engineLocator: null,
        v: 1,
        seq: 2,
        at: AT,
      }),
    ];
    const batchLines2: LogLine[] = [
      line(3, {
        type: "item.completed",
        runId: "run-1",
        item: { ...baseItem("m-2", 2, "run-1"), type: "assistant_message", messageId: "m-2", text: "second", streaming: false },
        engineLocator: null,
        v: 1,
        seq: 3,
        at: AT2,
      }),
    ];
    const liveBatchLines: LogLine[] = [
      line(4, {
        type: "item.completed",
        runId: "run-2",
        item: { ...baseItem("m-3", 3, "run-2"), type: "assistant_message", messageId: "m-3", text: "third", streaming: false },
        engineLocator: null,
        v: 1,
        seq: 4,
        at: AT2,
      }),
    ];

    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          // First push a line before thread_reset to verify pendingReplayLines is cleared on thread_reset!
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(99, {
              type: "item.completed",
              runId: "run-stale",
              item: { ...baseItem("stale", 99, "run-stale"), type: "assistant_message", messageId: "stale", text: "stale", streaming: false },
              engineLocator: null,
              v: 1,
              seq: 99,
              at: AT,
            }),
          },
          { type: "thread_reset", threadId: "t-1", reason: "epoch_changed", epoch: "ep-batch" },
          { type: "thread_event_batch", threadId: "t-1", lines: batchLines1 },
          { type: "thread_event_batch", threadId: "t-1", lines: batchLines2 },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-batch", seq: 3 } },
        ],
      },
    });

    const outcome = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(
              subscribeGoat2Thread(wire, { threadId: TID, acceptBoundedSnapshot: true }, { cursorStore: createGoat2ThreadCursorStore() }),
              (item) => Queue.offer(q, item),
            ),
          );
          const snap1 = yield* Queue.take(q);
          const sync1 = yield* Queue.take(q);

          const sub = host.sent.find((f) => f.type === "subscribe_thread");
          if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscribe_thread");

          // Now push a live thread_event_batch while caught up.
          host.push({ type: "thread_event_batch", subId: sub.subId, threadId: "t-1", lines: liveBatchLines });
          const snap2 = yield* Queue.take(q);

          yield* Fiber.interrupt(fiber);
          return { sub, snap1, sync1, snap2 };
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );

    expect(outcome.sub).toMatchObject({
      type: "subscribe_thread",
      threadId: "t-1",
      after: null,
      acceptBatches: true,
      compactWindow: true,
    });
    expect(outcome.sync1.kind).toBe("synchronized");
    if (outcome.snap1.kind !== "snapshot" || outcome.snap2.kind !== "snapshot") {
      throw new Error("expected snapshot items");
    }
    expect(outcome.snap1.projection.turnItems.map((i) => i.id)).toEqual(["m-1", "m-2"]);
    expect(outcome.snap2.projection.turnItems.map((i) => i.id)).toEqual(["m-1", "m-2", "m-3"]);
  });

  it("retains attachment-to-thread registration across reconnect resume with zero missed events", async () => {
    const cursorStore = createGoat2ThreadCursorStore();
    const { createGoat2AssetUrl } = await import("./mediaMethods.ts");
    const attId = "att-resume-1";
    const linesWithAttachment: LogLine[] = [
      line(1, {
        type: "item.completed",
        runId: "r-att-1",
        engineLocator: null,
        v: 1,
        seq: 1,
        at: AT,
        item: {
          ...baseItem("um-att-1", 0, "r-att-1"),
          type: "user_message",
          createdBy: "user",
          creationSource: "web",
          messageId: "um-att-1",
          inputIntent: "turn_start",
          text: "Look at this photo",
          attachments: [
            {
              type: "image",
              id: attId,
              name: "photo.png",
              mimeType: "image/png",
              sizeBytes: 1024,
            },
          ],
        },
      }),
    ];

    const host1 = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          ...linesWithAttachment.map((l) => ({ type: "thread_event" as const, threadId: "t-1", line: l })),
          { type: "thread_caught_up" as const, threadId: "t-1", cursor: { epoch: "ep-att", seq: 1 } },
        ],
      },
      command: (frame) => {
        if (frame.type === "create_asset_url") {
          return {
            type: "command_result",
            ok: true,
            value: {
              assetUrl: {
                relativeUrl: `/api/assets/tok-${frame.attachmentId}/photo.png`,
                expiresAt: Date.now() + 60_000,
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });

    const seqAfterCold = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire1 = yield* makeGoat2Wire(host1.socket);
          const items = Array.from(
            yield* Stream.runCollect(
              Stream.take(subscribeGoat2Thread(wire1, { threadId: TID }, { cursorStore }), 2),
            ),
          );
          const snap = items[0];
          if (!snap || snap.kind !== "snapshot") throw new Error("expected cold snapshot");
          const url1 = yield* createGoat2AssetUrl(wire1, {
            resource: { _tag: "attachment", attachmentId: attId, fileName: "photo.png", mimeType: "image/png" },
          });
          expect(url1.relativeUrl).toContain(attId);
          return snap.snapshotSequence;
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );

    // Reconnect on a fresh wire (simulating app background -> foreground) with zero missed events.
    const host2 = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_caught_up" as const, threadId: "t-1", cursor: { epoch: "ep-att", seq: 1 } },
        ],
      },
      command: (frame) => {
        if (frame.type === "create_asset_url") {
          return {
            type: "command_result",
            ok: true,
            value: {
              assetUrl: {
                relativeUrl: `/api/assets/tok-reconnected-${frame.attachmentId}/photo.png`,
                expiresAt: Date.now() + 60_000,
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });

    const reconnectedUrl = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire2 = yield* makeGoat2Wire(host2.socket);
          const items = Array.from(
            yield* Stream.runCollect(
              Stream.take(
                subscribeGoat2Thread(wire2, { threadId: TID, afterSequence: seqAfterCold }, { cursorStore }),
                1,
              ),
            ),
          );
          expect(items[0]?.kind).toBe("synchronized");
          return yield* createGoat2AssetUrl(wire2, {
            resource: { _tag: "attachment", attachmentId: attId, fileName: "photo.png", mimeType: "image/png" },
          });
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );

    expect(reconnectedUrl.relativeUrl).toBe(`/api/assets/tok-reconnected-${attId}/photo.png`);
  });
});

describe("subscribeGoat2Thread provider switch lock", () => {
  it("projects again when the providers frame arrives after the thread was opened", async () => {
    // Owner report: an existing Codex thread opened before the providers feed kept a Codex-only
    // model sheet, because the projection had read no handoff flag and no capabilities.
    let providersSubId: string | null = null;
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          { type: "thread_event", threadId: "t-1", line: line(2, { type: "run.started", runId: "run-1", inputIds: [], generation: 1, engineRef: null, v: 1, seq: 2, at: AT }) },
          { type: "thread_event", threadId: "t-1", line: line(3, { type: "run.finished", runId: "run-1", outcome: "completed", v: 1, seq: 3, at: AT }) },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 3 } },
        ],
        subscribe_providers: [],
      },
      onSend: (frame) => {
        if (frame.type === "subscribe_providers") providersSubId = frame.subId;
      },
    });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const queue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
      yield* Effect.forkChild(Stream.runForEach(
        subscribeGoat2Thread(wire, { threadId: TID }, { cursorStore: createGoat2ThreadCursorStore() }),
        (item) => Queue.offer(queue, item),
      ));
      const before = yield* Queue.take(queue);
      yield* Queue.take(queue);
      yield* Effect.forkChild(Stream.runDrain(subscribeGoat2ProviderUpdates(wire)));
      while (providersSubId === null) yield* Effect.yieldNow;
      host.push({
        type: "providers",
        subId: providersSubId,
        providerHandoff: true,
        providers: [{
          instanceId: "codex",
          driver: "codex",
          enabled: true,
          capabilities: { sessions: { supportsProviderSwitchingViaHandoff: true } },
          probe: { installed: true, version: "1.0.0", status: "ready", auth: { status: "authenticated" }, models: [], checkedAt: AT },
        }],
      });
      // The frame is dispatched synchronously; a few yields let the providers stream apply it.
      for (let i = 0; i < 10 && (yield* Queue.size(queue)) === 0; i += 1) yield* Effect.yieldNow;
      const after = (yield* Queue.size(queue)) > 0 ? yield* Queue.take(queue) : null;
      return { before, after };
    })));
    expect(result.after).not.toBeNull();
    if (result.before.kind !== "snapshot" || result.after?.kind !== "snapshot") {
      throw new Error("expected two snapshots");
    }
    expect(threadSupportsProviderHandoff(result.before.projection)).toBe(false);
    expect(threadSupportsProviderHandoff(result.after.projection)).toBe(true);
  });
});

describe("subscribeGoat2Thread provider switch lock on resume", () => {
  it("projects again on a resume without replay when providers arrived after the retained snapshot", async () => {
    // Reviewer repro (S38 P2): the first stream snapshots before the providers frame; a resume on a
    // wire that already has the frame used to emit only synchronized and keep the locked snapshot.
    const cursorStore = createGoat2ThreadCursorStore();
    const first = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          { type: "thread_event", threadId: "t-1", line: line(2, { type: "run.started", runId: "run-1", inputIds: [], generation: 1, engineRef: null, v: 1, seq: 2, at: AT }) },
          { type: "thread_event", threadId: "t-1", line: line(3, { type: "run.finished", runId: "run-1", outcome: "completed", v: 1, seq: 3, at: AT }) },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 3 } },
        ],
      },
    });
    const opened = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(first.socket);
      return Array.from(yield* Stream.runCollect(Stream.take(subscribeGoat2Thread(wire, { threadId: TID }, { cursorStore }), 2)));
    })));
    const retained = opened[0];
    if (retained?.kind !== "snapshot") throw new Error("missing first snapshot");
    expect(threadSupportsProviderHandoff(retained.projection)).toBe(false);

    let providersSubId: string | null = null;
    const second = makeHostDouble({
      subscriptions: {
        subscribe_thread: [{ type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 3 } }],
        subscribe_providers: [],
      },
      onSend: (frame) => {
        if (frame.type === "subscribe_providers") providersSubId = frame.subId;
      },
    });
    const resumed = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(second.socket);
      yield* Effect.forkChild(Stream.runDrain(subscribeGoat2ProviderUpdates(wire)));
      while (providersSubId === null) yield* Effect.yieldNow;
      second.push({
        type: "providers",
        subId: providersSubId,
        providerHandoff: true,
        providers: [{
          instanceId: "codex",
          driver: "codex",
          enabled: true,
          capabilities: { sessions: { supportsProviderSwitchingViaHandoff: true } },
          probe: { installed: true, version: "1.0.0", status: "ready", auth: { status: "authenticated" }, models: [], checkedAt: AT },
        }],
      });
      for (let i = 0; i < 10; i += 1) yield* Effect.yieldNow;
      return Array.from(yield* Stream.runCollect(Stream.take(
        subscribeGoat2Thread(wire, { threadId: TID, afterSequence: retained.snapshotSequence }, { cursorStore }),
        1,
      )));
    })));
    // The first item: a fresh snapshot (before the fix: only "synchronized", keeping the lock).
    expect(resumed[0]?.kind).toBe("snapshot");
    if (resumed[0]?.kind !== "snapshot") throw new Error("expected a fresh snapshot");
    expect(threadSupportsProviderHandoff(resumed[0].projection)).toBe(true);
  });

  it("projects live card.startHold and card.runStop updates, preserves across cursor resume, and clears on reset or finish", async () => {
    const cursorStore = createGoat2ThreadCursorStore();
    const firstCard: ThreadCard = {
      ...card(2),
      status: "running",
      activeRunId: "run-1",
      activeRunStartedAt: AT,
    };
    const first = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(2, {
              type: "run.started",
              runId: "run-1",
              inputIds: [],
              generation: 1,
              engineRef: null,
              v: 1,
              seq: 2,
              at: AT,
            }),
          },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 2 }, card: firstCard },
        ],
      },
    });

    const liveResult = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(first.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          yield* Effect.forkChild(
            Stream.runForEach(
              subscribeGoat2Thread(wire, { threadId: TID }, { cursorStore }),
              (item) => Queue.offer(q, item),
            ),
          );
          const initSnap = yield* Queue.take(q);
          yield* Queue.take(q); // synchronized
          expect(initSnap.kind).toBe("snapshot");

          // Live CardChanged overlay via threadRegistry emits a new snapshot with startHold immediately.
          recordGoat2ThreadCard(wire, {
            ...firstCard,
            cardSeq: 2,
            startHold: { runId: "run-1", reason: "unowned_turn", nativeTurnId: "native-11" },
          });
          const heldSnap = yield* Queue.take(q);

          // Live CardChanged overlay with runStop replaces/updates projection immediately.
          recordGoat2ThreadCard(wire, {
            ...firstCard,
            cardSeq: 2,
            runStop: { runId: "run-1", requestedAt: AT2, background: false },
          });
          const stoppedSnap = yield* Queue.take(q);
          return { initSnap, heldSnap, stoppedSnap };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    if (liveResult.heldSnap.kind !== "snapshot" || liveResult.stoppedSnap.kind !== "snapshot") {
      throw new Error("expected live snapshots");
    }
    expect(presentRunStartHold(liveResult.heldSnap.projection.runs)).toMatchObject({
      runId: "run-1",
      reason: "unowned_turn",
      nativeTurnId: "native-11",
    });
    expect(presentRunStop(liveResult.stoppedSnap.projection)).toMatchObject({
      state: "stopping",
      runId: "run-1",
      background: false,
    });

    const stoppedSnapshotSeq = liveResult.stoppedSnap.snapshotSequence;
    // Cursor resume when ThreadCaughtUp brings an unresponsive runStop at the SAME cursor/cardSeq emits updated snapshot.
    const second = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          {
            type: "thread_caught_up",
            threadId: "t-1",
            cursor: { epoch: "ep-1", seq: 2 },
            card: {
              ...firstCard,
              cardSeq: 2,
              runStop: { runId: "run-1", requestedAt: AT2, unresponsiveAt: AT2, background: false },
            },
          },
        ],
      },
    });
    const resumed = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(second.socket);
          return Array.from(
            yield* Stream.runCollect(
              Stream.take(
                subscribeGoat2Thread(
                  wire,
                  { threadId: TID, afterSequence: stoppedSnapshotSeq },
                  { cursorStore },
                ),
                2,
              ),
            ),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(resumed[0]?.kind).toBe("snapshot");
    if (resumed[0]?.kind !== "snapshot") throw new Error("expected resumed snapshot");
    const resumedSnapshotSeq = resumed[0].snapshotSequence;
    expect(presentRunStop(resumed[0].projection)).toMatchObject({
      state: "unresponsive",
      runId: "run-1",
    });

    // ThreadReset + cold replay without overlay clears runStop cleanly when run finished.
    const resetHost = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_reset", threadId: "t-1", reason: "epoch_changed", epoch: "ep-2" },
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(2, {
              type: "run.started",
              runId: "run-1",
              inputIds: [],
              generation: 1,
              engineRef: null,
              v: 1,
              seq: 2,
              at: AT,
            }),
          },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(3, {
              type: "run.finished",
              runId: "run-1",
              outcome: "interrupted",
              stoppedBy: "person",
              reason: "stopped",
              v: 1,
              seq: 3,
              at: AT2,
            }),
          },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-2", seq: 3 } },
        ],
      },
    });
    const afterReset = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(resetHost.socket);
          return Array.from(
            yield* Stream.runCollect(
              Stream.take(
                subscribeGoat2Thread(
                  wire,
                  { threadId: TID, afterSequence: resumedSnapshotSeq },
                  { cursorStore },
                ),
                2,
              ),
            ),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(afterReset[0]?.kind).toBe("snapshot");
    if (afterReset[0]?.kind !== "snapshot") throw new Error("expected snapshot after reset");
    expect(presentRunStartHold(afterReset[0].projection.runs)).toBeNull();
    expect(presentRunStop(afterReset[0].projection)).toBeNull();

    // Older-host fallback: same-cursor resume where `thread_caught_up` omits `card` after a prior
    // overlay MUST still emit a fresh snapshot clearing `startHold`/`runStop`.
    const oldHostCursorStore = createGoat2ThreadCursorStore();
    const initialOverlayHost = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-old", line: createdLine(1) },
          {
            type: "thread_event",
            threadId: "t-old",
            line: line(2, {
              type: "run.started",
              runId: "run-old-1",
              inputIds: [],
              generation: 1,
              engineRef: null,
              v: 1,
              seq: 2,
              at: AT,
            }),
          },
          {
            type: "thread_caught_up",
            threadId: "t-old",
            cursor: { epoch: "ep-old", seq: 2 },
            card: {
              ...card(2),
              id: "t-old",
              appliedSeq: 2,
              status: "running",
              activeRunId: "run-old-1",
              startHold: {
                runId: "run-old-1",
                reason: "unowned_turn",
                nativeTurnId: "native-old-1",
              },
            },
          },
        ],
      },
    });
    const oldInitial = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(initialOverlayHost.socket);
          return Array.from(
            yield* Stream.runCollect(
              Stream.take(
                subscribeGoat2Thread(
                  wire,
                  { threadId: ThreadId.make("t-old") },
                  { cursorStore: oldHostCursorStore },
                ),
                2,
              ),
            ),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(oldInitial[0]?.kind).toBe("snapshot");
    if (oldInitial[0]?.kind !== "snapshot") throw new Error("expected initial snapshot");
    const oldInitialSnapshotSeq = oldInitial[0].snapshotSequence;
    expect(presentRunStartHold(oldInitial[0].projection.runs)).not.toBeNull();

    const oldHostClearedNoCard = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          // Same cursor, NO `card` field (older host): must still emit snapshot clearing `startHold`.
          { type: "thread_caught_up", threadId: "t-old", cursor: { epoch: "ep-old", seq: 2 } },
        ],
      },
    });
    const oldResumed = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(oldHostClearedNoCard.socket);
          return Array.from(
            yield* Stream.runCollect(
              Stream.take(
                subscribeGoat2Thread(
                  wire,
                  {
                    threadId: ThreadId.make("t-old"),
                    afterSequence: oldInitialSnapshotSeq,
                  },
                  { cursorStore: oldHostCursorStore },
                ),
                2,
              ),
            ),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(oldResumed[0]?.kind).toBe("snapshot");
    if (oldResumed[0]?.kind !== "snapshot") throw new Error("expected cleared snapshot");
    expect(presentRunStartHold(oldResumed[0].projection.runs)).toBeNull();
  });

  it("routes orchestrationV2.stopHeldTurn to stop_held_turn wire command and refuses remote threads", async () => {
    const methods = registerGoat2Methods();
    const stopHeldTurn = methods[ORCHESTRATION_V2_WS_METHODS.stopHeldTurn];
    expect(stopHeldTurn).toBeDefined();

    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "stop_held_turn") {
          return {
            type: "command_result",
            ok: true,
            value: {
              threadId: frame.threadId,
              stopHeldTurnOutcome: frame.nativeTurnId === "native-held-9" ? "stopping" : "none",
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });

    const [stoppingResult, noneResult, remoteExit] = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const stopping = yield* stopHeldTurn(wire, {
            threadId: TID,
            nativeTurnId: "native-held-9",
          });
          const none = yield* stopHeldTurn(wire, {
            threadId: TID,
            nativeTurnId: "native-other",
          });
          const remote = yield* Effect.exit(
            stopHeldTurn(wire, {
              threadId: ThreadId.make("goat2-remote:peer-node:t-1"),
              nativeTurnId: "native-held-9",
            }),
          );
          return [stopping, none, remote] as const;
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(stoppingResult).toEqual({ outcome: "stopping" });
    expect(noneResult).toEqual({ outcome: "none" });
    expect(remoteExit._tag).toBe("Failure");

    const sentStopHeldTurns = host.sent.filter((f) => f.type === "stop_held_turn");
    expect(sentStopHeldTurns).toHaveLength(2);
    expect(sentStopHeldTurns[0]).toMatchObject({
      type: "stop_held_turn",
      threadId: "t-1",
      nativeTurnId: "native-held-9",
    });
    expect(sentStopHeldTurns[1]).toMatchObject({
      type: "stop_held_turn",
      threadId: "t-1",
      nativeTurnId: "native-other",
    });
  });

  it("routes goat2.goalControl to non-chat goal_control wire command for resume, pause, and clear", async () => {
    const methods = registerGoat2Methods();
    const goalControl = methods["goat2.goalControl"];
    expect(goalControl).toBeDefined();

    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "goal_control") {
          if (frame.action === "clear") {
            return {
              type: "command_result",
              ok: true,
              value: { threadId: frame.threadId, goalControl: { cleared: true } },
            };
          }
          return {
            type: "command_result",
            ok: true,
            value: {
              threadId: frame.threadId,
              goalControl: {
                goal: {
                  objective: "Ship 1-click goal controls",
                  status: frame.action === "pause" ? "paused" : "active",
                },
                cleared: false,
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });

    const [paused, resumed, cleared] = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const p = yield* goalControl!(wire, { threadId: "t-1", action: "pause" });
          const r = yield* goalControl!(wire, { threadId: "t-1", action: "resume" });
          const c = yield* goalControl!(wire, { threadId: "t-1", action: "clear" });
          return [p, r, c] as const;
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(paused).toMatchObject({ cleared: false, goal: { status: "paused" } });
    expect(resumed).toMatchObject({ cleared: false, goal: { status: "active" } });
    expect(cleared).toEqual({ cleared: true });

    const sentGoalControls = host.sent.filter((f) => f.type === "goal_control");
    expect(sentGoalControls).toHaveLength(3);
    expect(sentGoalControls.map((f) => f.action)).toEqual(["pause", "resume", "clear"]);
    // Never sends a chat message (send_input).
    expect(host.sent.some((f) => f.type === "send_input")).toBe(false);
  });

  it("emits live screen_cell completions in log-seq order (even with host ordinal 0) and registers screen_cell image attachment threads across live and resumed streams", async () => {
    const cursorStore = createGoat2ThreadCursorStore();
    const host1 = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(2, {
              type: "item.completed",
              runId: "run-1",
              item: {
                ...baseItem("ans-1", 1, "run-1"),
                type: "assistant_message",
                messageId: "ans-1",
                text: "First turn reply",
                streaming: false,
              },
              engineLocator: null,
              v: 1,
              seq: 2,
              at: AT,
            }),
          },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(3, {
              type: "item.completed",
              runId: "run-1",
              item: {
                // Real GOAT 2 host persists ScreenCell with ordinal 0 (mcp_ops.rs:2108).
                ...baseItem("sc-replay", 0, "run-1"),
                type: "screen_cell",
                cellStatus: "completed",
                action: "observe",
                engine: "aside",
                durationMs: 120,
                images: [
                  {
                    attachmentId: "sc-replay.0",
                    mimeType: "image/png",
                    width: 1280,
                    height: 800,
                    byteLen: 4096,
                  },
                ],
              },
              engineLocator: null,
              v: 1,
              seq: 3,
              at: AT,
            }),
          },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 3 } },
        ],
      },
      command: (frame) => {
        if (frame.type === "create_asset_url") {
          return {
            type: "command_result",
            ok: true,
            value: {
              assetUrl: {
                relativeUrl: `/api/assets/tok/${frame.attachmentId}.png`,
                expiresAt: 1_900_000_000_000,
              },
            },
          };
        }
        return undefined;
      },
    });

    const first = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host1.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(
              subscribeGoat2Thread(wire, { threadId: TID }, { cursorStore }),
              (item) => Queue.offer(q, item),
            ),
          );

          const snap = yield* Queue.take(q);
          const sync = yield* Queue.take(q);
          const replayThread = getGoat2AttachmentThread(wire, "sc-replay.0");
          const replayAsset = yield* createGoat2AssetUrl(wire, {
            resource: { _tag: "attachment", attachmentId: "sc-replay.0" },
          });

          const sub = host1.sent.find((f) => f.type === "subscribe_thread");
          if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscribe_thread");

          host1.push({
            type: "thread_event",
            subId: sub.subId,
            threadId: "t-1",
            line: line(4, {
              type: "item.completed",
              runId: "run-2",
              item: {
                // Host-realistic ordinal: 0 after an earlier ordinal: 1 item.
                ...baseItem("sc-live", 0, "run-2"),
                type: "screen_cell",
                cellStatus: "completed",
                action: "observe",
                engine: "aside",
                durationMs: 240,
                images: [
                  {
                    attachmentId: "sc-live.0",
                    mimeType: "image/png",
                    width: 1280,
                    height: 800,
                    byteLen: 8192,
                  },
                ],
              },
              engineLocator: null,
              v: 1,
              seq: 4,
              at: AT2,
            }),
          });

          const liveSnap = yield* Queue.take(q);
          const liveThread = getGoat2AttachmentThread(wire, "sc-live.0");
          const liveAsset = yield* createGoat2AssetUrl(wire, {
            resource: { _tag: "attachment", attachmentId: "sc-live.0" },
          });

          yield* Fiber.interrupt(fiber);
          return { snap, sync, replayThread, replayAsset, liveSnap, liveThread, liveAsset };
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );

    expect(first.replayThread).toBe(TID);
    expect(first.replayAsset.relativeUrl).toBe("/api/assets/tok/sc-replay.0.png");
    expect(first.liveSnap.kind).toBe("snapshot");
    if (first.liveSnap.kind !== "snapshot") throw new Error("expected snapshot for live screen_cell");
    // Must stay at the end of visibleTurnItems (log-seq order), never teleporting before ans-1 (ordinal 1).
    const orderedIds = first.liveSnap.projection.visibleTurnItems.map((row) => String(row.item.id));
    expect(orderedIds).toEqual(["ans-1", "sc-replay", "sc-live"]);
    expect(first.liveSnap.projection.turnItems.at(-1)).toMatchObject({
      type: "dynamic_tool",
      id: "sc-live",
      toolName: "screen_run",
    });
    expect(first.liveThread).toBe(TID);
    expect(first.liveAsset.relativeUrl).toBe("/api/assets/tok/sc-live.0.png");

    const afterSequence = first.liveSnap.snapshotSequence;
    expect(afterSequence).toBeGreaterThan(0);

    // Reconnecting on a fresh wire resuming from cursorStore must still register screen_cell images.
    const host2 = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-1", seq: 4 } },
        ],
      },
      command: (frame) => {
        if (frame.type === "create_asset_url") {
          return {
            type: "command_result",
            ok: true,
            value: {
              assetUrl: {
                relativeUrl: `/api/assets/resumed/${frame.attachmentId}.png`,
                expiresAt: 1_900_000_000_000,
              },
            },
          };
        }
        return undefined;
      },
    });

    const resumed = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host2.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(
              subscribeGoat2Thread(wire, { threadId: TID, afterSequence }, { cursorStore }),
              (item) => Queue.offer(q, item),
            ),
          );
          const syncItem = yield* Queue.take(q);
          expect(syncItem.kind).toBe("synchronized");
          const resumedAsset = yield* createGoat2AssetUrl(wire, {
            resource: { _tag: "attachment", attachmentId: "sc-live.0" },
          });
          yield* Fiber.interrupt(fiber);
          return resumedAsset;
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );

    expect(resumed.relativeUrl).toBe("/api/assets/resumed/sc-live.0.png");
  });

  it("registers attachment threads for html.render, mcp_app (including outputOmitted + outputMeta), dynamic_tool output image blocks, and clean-resumed running items", async () => {
    const cursorStore = createGoat2ThreadCursorStore();
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(1, {
              type: "item.completed",
              runId: "r-1",
              item: {
                ...baseItem("dt-html", 1, "r-1"),
                type: "dynamic_tool",
                toolName: "goat.html_render",
                input: null,
                outputOmitted: true,
                outputMeta: {
                  htmlRender: { attachmentId: "att-html-1", title: "Chart" },
                },
              },
              engineLocator: null,
              v: 1,
              seq: 1,
              at: AT,
            }),
          },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(2, {
              type: "item.completed",
              runId: "r-1",
              item: {
                ...baseItem("dt-app", 2, "r-1"),
                type: "dynamic_tool",
                toolName: "demo.widget",
                input: null,
                outputOmitted: true,
                outputMeta: {
                  goatMcpApp: {
                    attachmentId: "att-app-1",
                    server: "demo",
                    tool: "widget",
                    resourceUri: "ui://demo/widget",
                  },
                },
              },
              engineLocator: null,
              v: 1,
              seq: 2,
              at: AT,
            }),
          },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(3, {
              type: "item.completed",
              runId: "r-1",
              item: {
                ...baseItem("dt-img", 3, "r-1"),
                type: "dynamic_tool",
                toolName: "image_gen.imagegen",
                input: null,
                output: [{ type: "image", mimeType: "image/png", attachmentId: "timg-gen-1" }],
              },
              engineLocator: null,
              v: 1,
              seq: 3,
              at: AT,
            }),
          },
          {
            type: "item_started",
            threadId: "t-1",
            item: {
              ...baseItem("sc-running", 4, "r-1"),
              status: "running",
              completedAt: null,
              type: "screen_cell",
              cellStatus: "running",
              action: "observe",
              engine: "aside",
              durationMs: 120,
              images: [
                {
                  attachmentId: "sc-running.0",
                  mimeType: "image/png",
                  width: 640,
                  height: 400,
                  byteLen: 1024,
                },
              ],
            },
          },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-dt", seq: 3 } },
        ],
      },
    });

    const first = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(
              subscribeGoat2Thread(wire, { threadId: TID }, { cursorStore }),
              (item) => Queue.offer(q, item),
            ),
          );
          const snap = yield* Queue.take(q); // snapshot
          yield* Queue.take(q); // synchronized
          const found = {
            html: getGoat2AttachmentThread(wire, "att-html-1"),
            app: getGoat2AttachmentThread(wire, "att-app-1"),
            img: getGoat2AttachmentThread(wire, "timg-gen-1"),
            running: getGoat2AttachmentThread(wire, "sc-running.0"),
          };
          yield* Fiber.interrupt(fiber);
          return { found, afterSequence: snap.kind === "snapshot" ? snap.snapshotSequence : 0 };
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );

    expect(first.found).toEqual({
      html: TID,
      app: TID,
      img: TID,
      running: TID,
    });

    // Clean resume on a fresh wire (zero missed events) must re-register lines + running items.
    const host2 = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-dt", seq: 3 } },
        ],
      },
    });
    const resumed = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host2.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(
              subscribeGoat2Thread(wire, { threadId: TID, afterSequence: first.afterSequence }, { cursorStore }),
              (item) => Queue.offer(q, item),
            ),
          );
          yield* Queue.take(q); // synchronized
          const found = {
            html: getGoat2AttachmentThread(wire, "att-html-1"),
            app: getGoat2AttachmentThread(wire, "att-app-1"),
            img: getGoat2AttachmentThread(wire, "timg-gen-1"),
            running: getGoat2AttachmentThread(wire, "sc-running.0"),
          };
          yield* Fiber.interrupt(fiber);
          return found;
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );

    expect(resumed).toEqual({
      html: TID,
      app: TID,
      img: TID,
      running: TID,
    });
  });

  it("reuses warm in-memory cursorStore baseline on afterSequence mismatch without disk load or full after:null replay", async () => {
    const cursorStore = createGoat2ThreadCursorStore();
    const msg = (seq: number, text: string): LogLine =>
      line(seq, {
        type: "item.completed",
        runId: "run-1",
        item: { ...baseItem(`m-${seq}`, seq, "run-1"), type: "assistant_message", messageId: `m-${seq}`, text, streaming: false },
        engineLocator: null,
        v: 1,
        seq,
        at: AT,
      });

    // 1. Open and advance cursorStore to seq 2 (lastSequence = 1, then live event -> lastSequence = 3).
    let subId1 = "";
    const host1 = makeHostDouble({
      onSend: (frame) => {
        if (frame.type === "subscribe_thread") subId1 = frame.subId;
      },
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          { type: "thread_event", threadId: "t-1", line: msg(2, "first") },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-mem", seq: 2 } },
        ],
      },
    });
    const seqs = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host1.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(
              subscribeGoat2Thread(wire, { threadId: TID, acceptBoundedSnapshot: true }, { cursorStore }),
              (item) => Queue.offer(q, item),
            ),
          );
          const snap = yield* Queue.take(q);
          yield* Queue.take(q); // synchronized
          if (snap.kind !== "snapshot") throw new Error("expected snapshot");
          host1.push({ type: "thread_event", subId: subId1, threadId: "t-1", line: msg(3, "second") });
          yield* Queue.take(q); // turn-item.updated
          yield* Queue.take(q); // message.updated
          yield* Fiber.interrupt(fiber);
          return { staleSeq: snap.snapshotSequence, latestSeq: cursorStore.get("machine", "t-1")?.lastSequence ?? 0 };
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );
    expect(seqs.latestSeq).toBeGreaterThan(seqs.staleSeq);

    // 2. Reopen with older persisted afterSequence (e.g. after threadRetention eviction + older SQLite snapshot).
    let loadBaselineCalls = 0;
    let loadCursorCalls = 0;
    const host2 = makeHostDouble({
      subscriptions: {
        subscribe_thread: (frame) => {
          const afterSeq = frame.after?.seq ?? 0;
          return [
            ...(afterSeq < 4 ? [{ type: "thread_event" as const, threadId: "t-1", line: msg(4, "delta") }] : []),
            { type: "thread_caught_up" as const, threadId: "t-1", cursor: { epoch: "ep-mem", seq: 4 } },
          ];
        },
      },
    });
    const reopened = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host2.socket);
          const items = Array.from(
            yield* Stream.runCollect(
              Stream.take(
                subscribeGoat2Thread(
                  wire,
                  { threadId: TID, afterSequence: seqs.staleSeq, acceptBoundedSnapshot: true },
                  {
                    cursorStore,
                    loadBaseline: async () => {
                      loadBaselineCalls += 1;
                      return null;
                    },
                    loadCursor: async () => {
                      loadCursorCalls += 1;
                      return null;
                    },
                  },
                ),
                2,
              ),
            ),
          );
          return { sub: host2.sent.find((f) => f.type === "subscribe_thread"), items };
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );
    expect(loadBaselineCalls).toBe(0);
    expect(loadCursorCalls).toBe(0);
    expect(reopened.sub).toMatchObject({
      type: "subscribe_thread",
      after: { epoch: "ep-mem", seq: 3 },
    });
    expect(reopened.items[0]?.kind).toBe("snapshot");
    expect(reopened.items[1]?.kind).toBe("synchronized");
    if (reopened.items[0]?.kind === "snapshot") {
      expect(reopened.items[0].snapshotSequence).toBeGreaterThan(seqs.latestSeq);
      expect(reopened.items[0].projection.turnItems.map((i) => i.id)).toEqual(["m-2", "m-3", "m-4"]);
    }
  });

  it("avoids spurious double re-projection on clean Pen reconnect when subscribe_thread beats subscribe_cards, while still reflecting card changes and cleared overlays", async () => {
    const cursorStore = createGoat2ThreadCursorStore();
    const ownCard: ThreadCard = {
      ...card(2),
      engineRef: { driver: "codex", id: "prov-reconnect-1" },
      cardSeq: 5,
    };

    // 1. Initial connection with own card already in wire1 registry.
    const host1 = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          {
            type: "thread_event",
            threadId: "t-1",
            line: line(2, {
              type: "item.completed",
              runId: "run-1",
              item: { ...baseItem("m-1", 0, "run-1"), type: "assistant_message", messageId: "m-1", text: "Hi", streaming: false },
              engineLocator: null,
              v: 1,
              seq: 2,
              at: AT,
            }),
          },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-rc", seq: 2 }, card: ownCard },
        ],
      },
    });
    const seq1 = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire1 = yield* makeGoat2Wire(host1.socket);
          recordGoat2ThreadCard(wire1, ownCard);
          const items = Array.from(
            yield* Stream.runCollect(
              Stream.take(subscribeGoat2Thread(wire1, { threadId: TID }, { cursorStore }), 2),
            ),
          );
          const snap = items[0];
          if (snap?.kind !== "snapshot") throw new Error("expected snapshot");
          return snap.snapshotSequence;
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );

    // 2. Reconnect on fresh wire2 where subscribe_thread catches up BEFORE subscribe_cards delivers ownCard.
    let projectCalls = 0;
    const { projectGoat2Thread } = await import("./threadProjection.ts");
    const host2 = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-rc", seq: 2 }, card: ownCard },
        ],
      },
    });
    const reconnectOut = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire2 = yield* makeGoat2Wire(host2.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(
              subscribeGoat2Thread(
                wire2,
                { threadId: TID, afterSequence: seq1 },
                {
                  cursorStore,
                  projectThread: (state) => {
                    projectCalls += 1;
                    return projectGoat2Thread(state, { threadCard: getGoat2ThreadCard(wire2, TID) ?? null });
                  },
                },
              ),
              (item) => Queue.offer(q, item),
            ),
          );
          const firstItem = yield* Queue.take(q);
          // Now subscribe_cards delivers the unchanged ownCard on wire2 -> still 0 snapshots.
          recordGoat2ThreadCard(wire2, { ...ownCard });
          const afterUnchangedCard = yield* Effect.timeoutOption(Queue.take(q), "60 millis");
          // A real overlay change (fenced) MUST still trigger a snapshot.
          recordGoat2ThreadCard(wire2, {
            ...ownCard,
            cardSeq: 6,
            fenced: { at: AT2, reason: "log_write_failed" },
          });
          const afterFenced = yield* Effect.timeoutOption(Queue.take(q), "200 millis");
          yield* Fiber.interrupt(fiber);
          return { firstItem, afterUnchangedCard, afterFenced };
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );
    expect(reconnectOut.firstItem).toEqual({ kind: "synchronized" });
    expect(Option.isNone(reconnectOut.afterUnchangedCard)).toBe(true);
    expect(Option.isSome(reconnectOut.afterFenced) && reconnectOut.afterFenced.value.kind).toBe("snapshot");
    expect(projectCalls).toBe(1);

    // 3. Negative case: live startHold from wire2 -> reconnect on older host omitting frame.card MUST re-project to clear stale hold.
    const holdCursorStore = createGoat2ThreadCursorStore();
    const holdCard: ThreadCard = {
      ...ownCard,
      cardSeq: 7,
      status: "running",
      activeRunId: "run-2",
      startHold: { runId: "run-2", reason: "active_native_turn" },
    };
    const hostHold1 = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-1", line: createdLine(1) },
          { type: "thread_event", threadId: "t-1", line: line(2, { type: "run.started", runId: "run-2", inputIds: [], generation: 1, engineRef: null, v: 1, seq: 2, at: AT }) },
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-hold", seq: 2 } },
        ],
      },
    });
    const seqHold = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(hostHold1.socket);
          recordGoat2ThreadCard(wire, holdCard);
          const items = Array.from(
            yield* Stream.runCollect(
              Stream.take(subscribeGoat2Thread(wire, { threadId: TID }, { cursorStore: holdCursorStore }), 2),
            ),
          );
          const snap = items[0];
          if (snap?.kind !== "snapshot") throw new Error("expected snapshot");
          return snap.snapshotSequence;
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );
    const hostHold2 = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_caught_up", threadId: "t-1", cursor: { epoch: "ep-hold", seq: 2 } },
        ],
      },
    });
    const clearedHold = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(hostHold2.socket);
          return Array.from(
            yield* Stream.runCollect(
              Stream.take(
                subscribeGoat2Thread(wire, { threadId: TID, afterSequence: seqHold }, { cursorStore: holdCursorStore }),
                2,
              ),
            ),
          );
        }),
      ).pipe(Effect.timeout("5 seconds")),
    );
    expect(clearedHold[0]?.kind).toBe("snapshot");
    expect(clearedHold[1]?.kind).toBe("synchronized");
    if (clearedHold[0]?.kind === "snapshot") {
      expect(clearedHold[0].projection.runs[0]?.startHold).toBeUndefined();
    }
  });
});
