import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId, ORCHESTRATION_V2_WS_METHODS, ThreadId } from "@goat/contracts";
import { Effect, Fiber, Option, Queue, Stream, SubscriptionRef } from "effect";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { makeHarness, THREAD_ID } from "../state/threadsSync.testkit.ts";
import { awaitThreadState } from "../state/threadsSyncFixtures.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeGoat2Wire } from "./wire.ts";
import { registerGoat2ThreadMethods, subscribeGoat2Thread } from "./threadMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

const at = "2026-11-01T00:00:00Z";
const created = { v: 1, seq: 1, at, type: "thread.created", kind: "user", title: "New", projectId: "project", botId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: "/repo" }, followUpMode: "steer" } as const;
const cursor = { epoch: "e", seq: 1 };
const item = { id: "answer", threadId: "thread", runId: "run", providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 1, status: "running", title: null, startedAt: at, completedAt: null, updatedAt: at, type: "assistant_message", messageId: "message", text: "", streaming: true } as const;

describe("GOAT 2 thread method", () => {
  it("streams Codex text without an item_started frame", async () => {
    const host = makeHostDouble({ subscriptions: { subscribe_thread: [
      { type: "thread_event", threadId: "thread", line: created as never },
      { type: "thread_event", threadId: "thread", line: { v: 1, seq: 2, at, type: "run.started", runId: "run", inputIds: [], generation: 1, engineRef: null } as never },
      { type: "thread_caught_up", threadId: "thread", cursor },
    ] } });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const queue = yield* Queue.unbounded<import("@goat/contracts").OrchestrationV2ThreadStreamItem>();
      yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Thread(wire, { threadId: ThreadId.make("thread") }), v => Queue.offer(queue, v)));
      yield* Queue.take(queue); yield* Queue.take(queue);
      const sub = host.sent.find(f => f.type === "subscribe_thread");
      if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscription");
      host.push({ type: "text_append", subId: sub.subId, threadId: "thread", itemId: "answer", offset: 0, text: "hello" });
      return yield* Queue.take(queue);
    })).pipe(Effect.timeout("1 second")));
    expect(result).toMatchObject({kind:"event",event:{type:"turn-item.updated",payload:{type:"assistant_message",text:"hello"}}});
  });
  it("loads a unary projection and unsubscribes", async () => {
    const host = makeHostDouble({ subscriptions: { subscribe_thread: [
      { type: "thread_event", threadId: "thread", line: created as never },
      { type: "thread_caught_up", threadId: "thread", cursor },
    ] } });
    const projection = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* registerGoat2ThreadMethods()[ORCHESTRATION_V2_WS_METHODS.getThreadProjection](wire, { threadId: ThreadId.make("thread") });
    })));
    expect(projection.thread.title).toBe("New");
    expect(host.sent).toContainEqual(expect.objectContaining({ type: "unsubscribe" }));
  });
  it("replays, streams text, resynchronizes gaps and rebuilds after reset", async () => {
    const host = makeHostDouble({ subscriptions: { subscribe_thread: [
      { type: "thread_event", threadId: "thread", line: created as never },
      { type: "thread_caught_up", threadId: "thread", cursor },
    ] } });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const queue = yield* Queue.unbounded<import("@goat/contracts").OrchestrationV2ThreadStreamItem>();
      const fiber = yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Thread(wire, { threadId: ThreadId.make("thread"), acceptTextAppends: true }), v => Queue.offer(queue, v)));
      const first = yield* Queue.take(queue); const sync = yield* Queue.take(queue);
      const sub = host.sent.find(f => f.type === "subscribe_thread");
      if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscription");
      host.push({ type: "item_started", subId: sub.subId, threadId: "thread", item });
      const started = yield* Queue.take(queue); yield* Queue.take(queue);
      host.push({ type: "text_append", subId: sub.subId, threadId: "thread", itemId: "answer", offset: 0, text: "hi" });
      const appended = yield* Queue.take(queue); yield* Queue.take(queue);
      host.push({ type: "text_append", subId: sub.subId, threadId: "thread", itemId: "answer", offset: 8, text: "bad" });
      host.push({ type: "text_append", subId: sub.subId, threadId: "thread", itemId: "answer", offset: 0, text: "hello", replace: true });
      const replacement = yield* Queue.take(queue); yield* Queue.take(queue);
      host.push({ type: "thread_event", subId: sub.subId, threadId: "thread", line: { v: 1, seq: 2, at, type: "item.completed", runId: "run", item: { ...item, text: "final", streaming: false, status: "completed", completedAt: at } } });
      const completion = yield* Queue.take(queue); yield* Queue.take(queue);
      host.push({ type: "thread_reset", subId: sub.subId, threadId: "thread", reason: "epoch_changed" });
      host.push({ type: "thread_event", subId: sub.subId, threadId: "thread", line: { ...created, title: "Rebuilt" } });
      host.push({ type: "thread_caught_up", subId: sub.subId, threadId: "thread", cursor });
      const rebuilt = yield* Queue.take(queue); const rebuiltSync = yield* Queue.take(queue);
      yield* Fiber.interrupt(fiber);
      return { first, sync, started, appended, replacement, completion, rebuilt, rebuiltSync, sent: host.sent };
    })).pipe(Effect.timeout("10 seconds")));
    expect(result.first).toMatchObject({ kind: "snapshot", projection: { thread: { title: "New" } } });
    expect(result.sync.kind).toBe("synchronized");
    expect(result.started).toMatchObject({ kind: "event", event: { type: "turn-item.updated" } });
    expect(result.appended).toMatchObject({ kind: "text-append", offset: 0, event: { payload: { text: "hi" } } });
    expect(result.replacement).toMatchObject({ event: { payload: { text: "hello" } } });
    expect(result.completion).toMatchObject({ kind: "event", event: { type: "turn-item.updated", payload: { text: "final", streaming: false } } });
    expect(result.sent).toContainEqual(expect.objectContaining({ type: "resync_item", itemId: "answer" }));
    expect(result.rebuilt).toMatchObject({ kind: "snapshot", projection: { thread: { title: "Rebuilt" } } });
    expect(result.rebuiltSync.kind).toBe("synchronized");
  });
  it("emits a snapshot for a live line requiring one", async () => {
    const host = makeHostDouble({ subscriptions: { subscribe_thread: [
      { type: "thread_event", threadId: "thread", line: created as never },
      { type: "thread_caught_up", threadId: "thread", cursor },
    ] } });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const queue = yield* Queue.unbounded<import("@goat/contracts").OrchestrationV2ThreadStreamItem>();
      yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Thread(wire, { threadId: ThreadId.make("thread") }), value => Queue.offer(queue, value)));
      yield* Queue.take(queue); yield* Queue.take(queue);
      const sub = host.sent.find(f => f.type === "subscribe_thread");
      if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscription");
      host.push({ type: "thread_event", subId: sub.subId, threadId: "thread", line: { v: 99, seq: 2, at, type: "future.event" } });
      const update = yield* Queue.take(queue);
      return { update, remaining: yield* Queue.size(queue) };
    })).pipe(Effect.timeout("10 seconds")));
    expect(result.update).toMatchObject({ kind: "snapshot", projection: { thread: { title: "New" } } });
    expect(result.remaining).toBe(0);
  });

  it("fails the subscription with the wire close error", async () => {
    const host = makeHostDouble({ subscriptions: { subscribe_thread: [
      { type: "thread_event", threadId: "thread", line: created as never },
      { type: "thread_caught_up", threadId: "thread", cursor },
    ] } });
    const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const ready = yield* Queue.unbounded<void>();
      const fiber = yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Thread(wire, { threadId: ThreadId.make("thread") }), value => value.kind === "synchronized" ? Queue.offer(ready, undefined) : Effect.void).pipe(Effect.flip));
      yield* Queue.take(ready);
      host.drop(1006, "network lost");
      return yield* Fiber.join(fiber);
    })).pipe(Effect.timeout("10 seconds")));
    expect(error).toMatchObject({ _tag: "Goat2WireClosedError", code: 1006, reason: "network lost" });
  });

  it("projects replay and live items into the real v1 thread state through a GOAT 2 session", async () => {
    const replay = { ...item, id: "replay", messageId: "replay-message", threadId: THREAD_ID, text: "from replay", status: "completed", streaming: false, completedAt: at } as const;
    const live = { ...replay, id: "live", messageId: "live-message", ordinal: 2, text: "live completion" } as const;
    const streaming = { ...item, id: "stream", messageId: "stream-message", threadId: THREAD_ID, ordinal: 3 } as const;
    const host = makeHostDouble({ subscriptions: { subscribe_thread: [
      { type: "thread_event", threadId: THREAD_ID, line: created as never },
      { type: "thread_event", threadId: THREAD_ID, line: { v: 1, seq: 2, at, type: "item.completed", runId: "run", item: replay, engineLocator: null } },
      { type: "thread_caught_up", threadId: THREAD_ID, cursor: { ...cursor, seq: 2 } },
    ] } });
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const h = yield* makeHarness();
      const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
      const session = yield* makeGoat2RpcSession({ environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null }, host.socket, { recordIdentity: false });
      yield* session.ready;
      yield* SubscriptionRef.set(h.supervisorSession, Option.some(session));
      const replayed = yield* awaitThreadState(h.observed, state => Option.exists(state.data, data => data.visibleTurnItems.some(value => value.item.type === "assistant_message" && value.item.text === "from replay")));
      expect(Option.getOrThrow(replayed.data).visibleTurnItems.map(value => value.item.id)).toContain("goat2-item:run:replay");
      const sub = host.sent.find(f => f.type === "subscribe_thread");
      if (!sub || sub.type !== "subscribe_thread") throw new Error("missing subscription");
      host.push({ type: "thread_event", subId: sub.subId, threadId: THREAD_ID, line: { v: 1, seq: 3, at, type: "item.completed", runId: "run", item: live } });
      const completed = yield* awaitThreadState(h.observed, state => Option.exists(state.data, data => data.visibleTurnItems.some(value => value.item.type === "assistant_message" && value.item.text === "live completion")));
      expect(Option.getOrThrow(completed.data).visibleTurnItems.map(value => value.item.id)).toContain("goat2-item:run:live");
      host.push({ type: "item_started", subId: sub.subId, threadId: THREAD_ID, item: streaming });
      host.push({ type: "text_append", subId: sub.subId, threadId: THREAD_ID, itemId: "stream", offset: 0, text: "streamed" });
      const appended = yield* awaitThreadState(h.observed, state => Option.exists(state.data, data => data.visibleTurnItems.some(value => value.item.type === "assistant_message" && value.item.text === "streamed")));
      expect(Option.getOrThrow(appended.data).visibleTurnItems.map(value => value.item.id)).toEqual(["goat2-item:run:replay", "goat2-item:run:live", "goat2-item:run:stream"]);
    })).pipe(Effect.timeout("10 seconds")));
  });

});
