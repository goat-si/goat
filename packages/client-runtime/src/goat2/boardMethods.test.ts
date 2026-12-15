import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import { describe, expect, it } from "vite-plus/test";
import { registerGoat2BoardMethods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

describe("board wire methods", () => {
  it("routes early updates by board, ends on resync and unsubscribes without a client request id", async () => {
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({ onSend(frame, { push }) {
        if (frame.type === "subscribe_board") {
          push({ type: "board_update", boardId: "other", update: { type: "resync", boardId: "other", error: { code: "gap", message: "other" } } });
          push({ type: "board_update", boardId: frame.boardId, update: { type: "resync", boardId: frame.boardId, error: { code: "gap", message: "refresh" } } });
          push({ type: "command_result", reqId: frame.reqId, ok: true, value: { boardSubscription: { boardId: frame.boardId, afterSeq: 0 } } });
        }
        if (frame.type === "unsubscribe_board") push({ type: "command_result", reqId: frame.reqId, ok: true });
      } });
      const wire = yield* makeGoat2Wire(host.socket);
      const events = yield* registerGoat2BoardMethods()["goat2.subscribeBoard"](wire, { boardId: "brd_t" }).pipe(Stream.runCollect);
      return { events: Array.from(events), sent: host.sent };
    })));
    expect(result.events.map(event => event.type)).toEqual(["subscribed", "update"]);
    expect(result.events[1]).toMatchObject({ update: { boardId: "brd_t", type: "resync" } });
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
