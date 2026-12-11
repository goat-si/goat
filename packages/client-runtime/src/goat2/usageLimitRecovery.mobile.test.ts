import { describe, expect, it } from "vite-plus/test";
import * as Effect from "effect/Effect";
import { registerGoat2Methods } from "./shellMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

describe("phone usage limit commands", () => {
  it("routes retry and dismissal to the remote machine with the run fence", async () => {
    const host = makeHostDouble();
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const methods = registerGoat2Methods();
      yield* methods["goat2.retryUsageLimit"](wire, { threadId: "goat2-remote:peer:thread", runId: "run-1" });
      yield* methods["goat2.dismissUsageLimit"](wire, { threadId: "goat2-remote:peer:thread", requestId: "usage_limit:1:run-1" });
    })));
    expect(host.sent).toEqual(expect.arrayContaining([
      expect.objectContaining({ type: "retry_thread", threadId: "thread", machine: { nodeId: "peer", name: "peer" }, expectedRunId: "run-1" }),
      expect.objectContaining({ type: "resolve_request", threadId: "thread", machine: { nodeId: "peer", name: "peer" }, requestId: "usage_limit:1:run-1", outcome: "cancel" }),
    ]));
  });
});

it("projects an open limit and preserves a withdrawn failed run after a model switch", async () => {
  const { emptyThreadState } = await import("./threadProjection.ts");
  const { recoveryForGoat2ThreadState } = await import("./threadMethod.ts");
  const opened = { v: 1, seq: 2, at: "2026-01-01T00:00:00Z", type: "request.opened", requestId: "usage_limit:1:run-1", runId: null, itemId: null, kind: "usage_limit", summary: "429", openedAt: "2026-01-01T00:00:00Z" } as const;
  const finished = { v: 1, seq: 3, at: "2026-01-01T00:00:01Z", type: "run.finished", runId: "run-1", outcome: "failed" } as const;
  const withdrawn = { v: 1, seq: 4, at: "2026-01-01T00:00:02Z", type: "request.resolved", requestId: opened.requestId, outcome: "withdrawn" } as const;
  const state = { ...emptyThreadState("thread"), lines: [opened, finished] };
  expect(recoveryForGoat2ThreadState(state)).toMatchObject({ requestId: opened.requestId, runId: "run-1", summary: "429" });
  expect(recoveryForGoat2ThreadState({ ...state, lines: [...state.lines, withdrawn] })).toMatchObject({ requestId: null, runId: "run-1" });
});

it("publishes recovery from the live thread subscription", async () => {
  const { ThreadId } = await import("@goat2/contracts");
  const Stream = await import("effect/Stream");
  const Fiber = await import("effect/Fiber");
  const { subscribeGoat2Thread, subscribeGoat2UsageLimitRecovery } = await import("./threadMethod.ts");
  const at = "2026-01-01T00:00:00Z";
  const host = makeHostDouble({ subscriptions: { subscribe_thread: [
    { type: "thread_event", threadId: "thread", line: { v: 1, seq: 1, at, type: "request.opened", requestId: "usage_limit:1:run-1", runId: null, itemId: null, kind: "usage_limit", summary: "429" } },
    { type: "thread_event", threadId: "thread", line: { v: 1, seq: 2, at, type: "run.finished", runId: "run-1", outcome: "failed" } },
    { type: "thread_caught_up", threadId: "thread", cursor: { epoch: "ep-1", seq: 2 } },
  ] } });
  const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    const recovery = yield* Stream.runHead(Stream.filter(subscribeGoat2UsageLimitRecovery(wire, { threadId: "thread" }), (value) => value?.requestId === "usage_limit:1:run-1")).pipe(Effect.forkScoped);
    const subscription = yield* Stream.runDrain(subscribeGoat2Thread(wire, { threadId: ThreadId.make("thread") })).pipe(Effect.forkScoped);
    const value = yield* Fiber.join(recovery).pipe(Effect.timeout("5 seconds"));
    yield* Fiber.interrupt(subscription);
    return value;
  })));
  expect(result).toMatchObject({ _tag: "Some", value: { requestId: "usage_limit:1:run-1", runId: "run-1" } });
});
