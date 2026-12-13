import { describe, expect, it } from "@effect/vitest";
import { ThreadId, type OrchestrationV2ThreadStreamItem } from "@goat2/contracts";
import type { LogLine } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";

import { subscribeGoat2Thread } from "./threadMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

// Live repro 2026-12-06 00:22 KST: after goat_send_to_user(result) the model streamed "전송했습니다." and the phone
// drew it as a second bubble. The direct (non-snapshot) stream events must leave that chatter out too.
const AT = "2026-12-06T00:22:00.000Z";
const TID = ThreadId.make("t-bot");
const line = (seq: number, body: Record<string, unknown>): LogLine => ({ ...body, v: 1, seq, at: AT }) as LogLine;

const created = line(1, {
  type: "thread.created",
  kind: "bot",
  title: "GOAT Bot",
  projectId: null,
  botId: "main",
  parent: null,
  engine: {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    cwd: "/repo",
  },
  followUpMode: "steer",
});
const filler = {
  id: "a-9",
  threadId: "t-bot",
  runId: "run-1",
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal: 3,
  status: "completed",
  title: null,
  startedAt: AT,
  completedAt: AT,
  updatedAt: AT,
  type: "assistant_message",
  messageId: "m-a-9",
  text: "전송했습니다.",
  streaming: false,
};

function texts(item: OrchestrationV2ThreadStreamItem): string[] {
  if (item.kind === "snapshot") return item.projection.messages.map((message) => message.text);
  if (item.kind === "event") {
    const payload = item.event.payload as { readonly text?: unknown };
    return typeof payload.text === "string" ? [payload.text] : [];
  }
  return [];
}

describe("subscribeGoat2Thread on a bot thread after a delivered result", () => {
  it("never streams or completes the run's turn-closing chatter as a message", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-bot", line: created },
          { type: "thread_event", threadId: "t-bot", line: line(2, { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "하이", clientRequestId: "k-1" }) },
          { type: "thread_event", threadId: "t-bot", line: line(3, { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null }) },
          { type: "thread_event", threadId: "t-bot", line: line(4, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text: "안녕하세요! GOAT입니다." }) },
          { type: "thread_caught_up", threadId: "t-bot", cursor: { epoch: "ep-1", seq: 4 } },
        ],
      },
    });
    const seen = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(subscribeGoat2Thread(wire, { threadId: TID }, { textAppendBatchMs: 0 }), (item) => Queue.offer(q, item)),
          );
          const items: OrchestrationV2ThreadStreamItem[] = [yield* Queue.take(q), yield* Queue.take(q)];
          const sub = host.sent.find((frame) => frame.type === "subscribe_thread");
          if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscribe_thread");
          host.push({ type: "item_started", subId: sub.subId, threadId: "t-bot", item: { ...filler, status: "running", completedAt: null, text: "", streaming: true } as never });
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-bot", itemId: "a-9", offset: 0, text: "전송했" });
          host.push({ type: "thread_event", subId: sub.subId, threadId: "t-bot", line: line(5, { type: "item.completed", runId: "run-1", item: filler, engineLocator: null }) });
          host.push({ type: "thread_event", subId: sub.subId, threadId: "t-bot", line: line(6, { type: "run.finished", runId: "run-1", outcome: "completed" }) });
          // The completion's snapshot, then run.finished's snapshot: nothing else may come first.
          for (;;) {
            const item = yield* Queue.take(q);
            items.push(item);
            if (item.kind === "snapshot" && item.projection.runs.every((run) => run.status !== "running")) break;
          }
          yield* Fiber.interrupt(fiber);
          return items;
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    const all = seen.flatMap(texts);
    expect(all).toContain("안녕하세요! GOAT입니다.");
    expect(all.filter((text) => text.startsWith("전송했"))).toEqual([]);
  });

  it("never flashes NO_REPLY across live text_append, item_started, or item.completed on a bot thread", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-bot", line: created },
          { type: "thread_event", threadId: "t-bot", line: line(2, { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "ping", clientRequestId: "k-1" }) },
          { type: "thread_event", threadId: "t-bot", line: line(3, { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null }) },
          { type: "thread_caught_up", threadId: "t-bot", cursor: { epoch: "ep-1", seq: 3 } },
        ],
      },
    });
    const noReplyItem = { ...filler, id: "a-nr", messageId: "m-a-nr", text: "NO_REPLY" };
    const realItem = { ...filler, id: "a-real", messageId: "m-a-real", text: "NO_PROBLEM here" };
    const seen = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(subscribeGoat2Thread(wire, { threadId: TID }, { textAppendBatchMs: 0 }), (item) => Queue.offer(q, item)),
          );
          const items: OrchestrationV2ThreadStreamItem[] = [yield* Queue.take(q), yield* Queue.take(q)];
          const sub = host.sent.find((frame) => frame.type === "subscribe_thread");
          if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscribe_thread");
          // Streamed and completed NO_REPLY must never appear in any event or snapshot.
          host.push({ type: "item_started", subId: sub.subId, threadId: "t-bot", item: { ...noReplyItem, status: "running", completedAt: null, text: "", streaming: true } as never });
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-bot", itemId: "a-nr", offset: 0, text: "NO" });
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-bot", itemId: "a-nr", offset: 2, text: "_REPLY" });
          host.push({ type: "thread_event", subId: sub.subId, threadId: "t-bot", line: line(4, { type: "item.completed", runId: "run-1", item: noReplyItem, engineLocator: null }) });
          // Diverging prefix must still stream and complete cleanly.
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-bot", itemId: "a-real", offset: 0, text: "NO" });
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-bot", itemId: "a-real", offset: 2, text: "_PROBLEM here" });
          host.push({ type: "thread_event", subId: sub.subId, threadId: "t-bot", line: line(5, { type: "item.completed", runId: "run-1", item: realItem, engineLocator: null }) });
          host.push({ type: "thread_event", subId: sub.subId, threadId: "t-bot", line: line(6, { type: "run.finished", runId: "run-1", outcome: "completed" }) });
          for (;;) {
            const item = yield* Queue.take(q);
            items.push(item);
            if (item.kind === "snapshot" && item.projection.runs.every((run) => run.status !== "running")) break;
          }
          yield* Fiber.interrupt(fiber);
          return items;
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    const all = seen.flatMap(texts);
    expect(all.filter((text) => text === "NO" || text === "NO_REPLY")).toEqual([]);
    expect(all).toContain("NO_PROBLEM here");
  });

  it("preserves deferred item_started messageId on divergence and never leaks held NO_REPLY during pure resequence", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_thread: [
          { type: "thread_event", threadId: "t-bot", line: created },
          { type: "thread_event", threadId: "t-bot", line: line(2, { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "ping", clientRequestId: "k-1" }) },
          { type: "thread_event", threadId: "t-bot", line: line(3, { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null }) },
          { type: "thread_caught_up", threadId: "t-bot", cursor: { epoch: "ep-1", seq: 3 } },
        ],
      },
    });
    const realItem = { ...filler, id: "a-real", messageId: "m-a-real", ordinal: 42, text: "NO_PROBLEM here" };
    const seen = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const q = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(subscribeGoat2Thread(wire, { threadId: TID }, { textAppendBatchMs: 0 }), (item) => Queue.offer(q, item)),
          );
          const items: OrchestrationV2ThreadStreamItem[] = [yield* Queue.take(q), yield* Queue.take(q)];
          const sub = host.sent.find((frame) => frame.type === "subscribe_thread");
          if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscribe_thread");

          // 1. Trigger needsPureResequence while a pure NO_REPLY stream is held in state.streaming.
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-bot", itemId: "tool-1", offset: 0, text: "ok\n", streamKind: "command_output" });
          items.push(yield* Queue.take(q));
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-bot", itemId: "a-nr-pure", offset: 0, text: "NO_REPLY" });
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-bot", itemId: "r-1", offset: 0, text: "thinking...", streamKind: "reasoning_text" });
          items.push(yield* Queue.take(q));

          // 2. Deferred item_started with text: "" and distinct messageId must keep its metadata on divergence.
          host.push({ type: "item_started", subId: sub.subId, threadId: "t-bot", item: { ...realItem, status: "running", completedAt: null, text: "", streaming: true } as never });
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-bot", itemId: "a-real", offset: 0, text: "NO" });
          host.push({ type: "text_append", subId: sub.subId, threadId: "t-bot", itemId: "a-real", offset: 2, text: "_PROBLEM here" });
          // Wait for both item.updated and message.updated before completion so the live streaming emission is observed.
          items.push(yield* Queue.take(q), yield* Queue.take(q));
          host.push({ type: "thread_event", subId: sub.subId, threadId: "t-bot", line: line(4, { type: "item.completed", runId: "run-1", item: realItem, engineLocator: null }) });
          host.push({ type: "thread_event", subId: sub.subId, threadId: "t-bot", line: line(5, { type: "run.finished", runId: "run-1", outcome: "completed" }) });
          for (;;) {
            const item = yield* Queue.take(q);
            items.push(item);
            if (item.kind === "snapshot" && item.projection.runs.every((run) => run.status !== "running")) break;
          }
          yield* Fiber.interrupt(fiber);
          return items;
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    const allTexts = seen.flatMap(texts);
    expect(allTexts.filter((text) => text === "NO" || text === "NO_REPLY")).toEqual([]);
    const realMsgIds = seen.flatMap((entry) => {
      if (entry.kind !== "event" || entry.event.type !== "message.updated") return [];
      const payload = entry.event.payload as { readonly id?: unknown; readonly text?: unknown };
      return payload.text === "NO_PROBLEM here" ? [String(payload.id)] : [];
    });
    expect(realMsgIds.length).toBeGreaterThanOrEqual(2);
    expect(new Set(realMsgIds)).toEqual(new Set(["m-a-real"]));
    const realItemOrdinals = seen.flatMap((entry) => {
      if (entry.kind !== "event" || entry.event.type !== "turn-item.updated") return [];
      const payload = entry.event.payload as { readonly id?: unknown; readonly ordinal?: unknown };
      return payload.id === "a-real" ? [payload.ordinal] : [];
    });
    expect(realItemOrdinals).toEqual([42, 42]);
  });
});
