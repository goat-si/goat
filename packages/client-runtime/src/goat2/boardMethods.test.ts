import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import * as Deferred from "effect/Deferred";
import * as Fiber from "effect/Fiber";
import { describe, expect, it } from "vite-plus/test";
import { registerGoat2BoardMethods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

describe("board wire methods", () => {
  it("keeps the host watch until the last of two streams ends, including late cleanup", async () => {
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({ onSend(frame, { push }) {
        if (frame.type === "subscribe_board") push({ type: "command_result", reqId: frame.reqId, ok: true, value: { boardSubscription: { boardId: frame.boardId, afterSeq: 0 } } });
        if (frame.type === "unsubscribe_board") push({ type: "command_result", reqId: frame.reqId, ok: true });
      } });
      const wire = yield* makeGoat2Wire(host.socket);
      const firstReady = yield* Deferred.make<void>();
      const secondReady = yield* Deferred.make<void>();
      const update = yield* Deferred.make<void>();
      const stream = () => registerGoat2BoardMethods()["goat2.subscribeBoard"](wire, { boardId: "brd_t" });
      const first = yield* Effect.forkChild(stream().pipe(Stream.runForEach(event => event.type === "subscribed" ? Deferred.succeed(firstReady, undefined) : Effect.void)));
      yield* Deferred.await(firstReady);
      const second = yield* Effect.forkChild(stream().pipe(Stream.runForEach(event => event.type === "subscribed" ? Deferred.succeed(secondReady, undefined) : Deferred.succeed(update, undefined))));
      yield* Deferred.await(secondReady);
      yield* Fiber.interrupt(first);
      yield* Effect.yieldNow;
      const before = host.sent.filter(frame => frame.type === "unsubscribe_board").length;
      host.push({ type: "board_update", boardId: "brd_t", update: { type: "resync", boardId: "brd_t", error: { code: "gap", message: "refresh" } } });
      yield* Deferred.await(update);
      yield* Fiber.await(second);
      yield* Effect.yieldNow;
      return { before, after: host.sent.filter(frame => frame.type === "unsubscribe_board").length };
    })));
    expect(result).toEqual({ before: 0, after: 1 });
  });
  it("routes early updates by board, ends on resync and unsubscribes without a client request id", async () => {
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({ onSend(frame, { push }) {
        if (frame.type === "subscribe_board") {
          push({ type: "board_update", boardId: frame.boardId, update: { type: "channels", boardId: frame.boardId, revision: 2, channels: [] } });
          push({ type: "board_update", boardId: "other", update: { type: "resync", boardId: "other", error: { code: "gap", message: "other" } } });
          push({ type: "board_update", boardId: frame.boardId, update: { type: "resync", boardId: frame.boardId, error: { code: "gap", message: "refresh" } } });
          push({ type: "command_result", reqId: frame.reqId, ok: true, value: { boardSubscription: { boardId: frame.boardId, afterSeq: 0 } } });
        }
        if (frame.type === "unsubscribe_board") push({ type: "command_result", reqId: frame.reqId, ok: true });
      } });
      const wire = yield* makeGoat2Wire(host.socket);
      const events = yield* registerGoat2BoardMethods()["goat2.subscribeBoard"](wire, { boardId: "brd_t", v2: true }).pipe(Stream.runCollect);
      return { events: Array.from(events), sent: host.sent };
    })));
    expect(result.events.map(event => event.type)).toEqual(["subscribed", "update", "update"]);
    expect(result.sent.find(frame => frame.type === "subscribe_board")).toMatchObject({ v2: true });
    expect(result.events[1]).toMatchObject({ update: { boardId: "brd_t", type: "channels", revision: 2 } });
    expect(result.events[2]).toMatchObject({ update: { boardId: "brd_t", type: "resync" } });
    const frames = result.sent.filter(frame => frame.type === "subscribe_board" || frame.type === "unsubscribe_board");
    expect(frames.map(frame => frame.type)).toEqual(["subscribe_board", "unsubscribe_board"]);
    expect(frames.every(frame => !("clientRequestId" in frame))).toBe(true);
  });
  it("sends an idempotency key for board actions and preserves refusal reasons", async () => {
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({ command: () => ({ type: "command_result", ok: false, error: { code: "conflict", reason: "plan_conflict", message: "changed", retryable: false } }) });
      const wire = yield* makeGoat2Wire(host.socket);
      const error = yield* Effect.result(registerGoat2BoardMethods()["goat2.boardAction"](wire, { action: "summary", boardId: "brd_t" }));
      return { error, sent: host.sent };
    })));
    expect(result.error).toMatchObject({ _tag: "Failure", failure: { reason: "plan_conflict" } });
    expect(result.sent.find(frame => frame.type === "board_action")).toHaveProperty("clientRequestId");
  });
  it("fails a refused subscription with the host's board reason", async () => {
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({ onSend(frame, { push }) {
        if (frame.type === "subscribe_board") push({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "conflict", reason: "epoch_mismatch", message: "old epoch", retryable: false } });
      } });
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* Effect.result(registerGoat2BoardMethods()["goat2.subscribeBoard"](wire, { boardId: "brd_t" }).pipe(Stream.runCollect));
    })));
    expect(result).toMatchObject({ _tag: "Failure", failure: { reason: "epoch_mismatch" } });
  });
});
