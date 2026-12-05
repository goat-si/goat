// S5c-C2: the phone's bot model policy session methods against a host double: a one-reply model goes out only to a host
// whose host_status says botModelPolicy, drops the held input first and carries send_input.modelOverride under its own
// clientRequestId; backups are update_bot.approvedFallbacks on such a host only; refusals keep their ModelUnavailable.
import * as Effect from "effect/Effect";
import type * as Scope from "effect/Scope";
import { describe, expect, it } from "vite-plus/test";
import {
  GOAT2_BOT_MODEL_POLICY_METHODS,
  getGoat2BotModelPolicyFacts,
  recordGoat2BotModelPolicyLines,
  registerGoat2BotModelPolicyMethods,
  sendGoat2ReplyOverride,
  writeGoat2BotBackups,
} from "./botModelPolicyMethods.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E, Scope.Scope>) => Effect.runPromise(Effect.scoped(effect));
const STATUS = { type: "host_status", pressure: { level: "normal" }, disk: { totalBytes: 1, freeBytes: 1 }, admission: { running: 0, starting: 0 } };
const SEL = { instanceId: "codex", model: "gpt-5-mini" };

function host(policy: boolean, command?: (frame: { type: string }) => unknown) {
  return makeHostDouble({
    subscriptions: { subscribe_host_status: [{ ...STATUS, ...(policy ? { botModelPolicy: true } : {}) }] },
    ...(command ? { command } : {}),
  } as Parameters<typeof makeHostDouble>[0]);
}

describe("goat2 bot model policy methods (S5c-C2)", () => {
  it("refuses a one-reply model on a host without the policy and sends nothing", async () => {
    const h = host(false);
    const result = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      return yield* sendGoat2ReplyOverride(wire, { threadId: "t1", text: "again", selection: SEL, threadProvider: "codex", requestId: "rq-1", clientRequestId: "ov-r1" });
    }));
    expect(result.ok).toBe(false);
    expect(h.sent.some((f) => f.type === "send_input" || f.type === "resolve_request")).toBe(false);
  });

  it("sends the held text once with modelOverride under the caller's clientRequestId, then drops the hold", async () => {
    const h = host(true);
    const result = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      return yield* sendGoat2ReplyOverride(wire, { threadId: "t1", text: "again", selection: SEL, threadProvider: "codex", requestId: "rq-1", clientRequestId: "ov-r1" });
    }));
    expect(result).toEqual({ ok: true });
    const sent = h.sent.filter((f) => f.type === "resolve_request" || f.type === "send_input");
    expect(sent.map((f) => f.type)).toEqual(["send_input", "resolve_request"]);
    expect(sent[0]).toMatchObject({ threadId: "t1", text: "again", mode: "followup", clientRequestId: "ov-r1", modelOverride: { selection: SEL } });
    expect(sent[1]).toMatchObject({ threadId: "t1", requestId: "rq-1", outcome: "dropped" });
    expect((sent[1] as { clientRequestId: string }).clientRequestId).not.toBe("ov-r1");
    expect(h.sent.some((f) => f.type === "update_bot" || f.type === "change_thread")).toBe(false);
  });

  it("keeps the host's ModelUnavailable when the override itself is refused", async () => {
    const h = host(true, (frame) => frame.type === "send_input"
      ? { type: "command_result", ok: false, error: { code: "unavailable", reason: "not_available", message: "gpt-5-mini is not available", retryable: false, details: { reason: "model_unavailable", selection: SEL } } }
      : { type: "command_result", ok: true });
    const result = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      return yield* sendGoat2ReplyOverride(wire, { threadId: "t1", text: "again", selection: SEL, threadProvider: "codex", clientRequestId: "ov-r1" });
    }));
    expect(result).toEqual({ ok: false, message: "gpt-5-mini is not available", unavailable: { reason: "model_unavailable", selection: SEL } });
  });

  it("one attempt per refused reply: another model under the same key is refused here and never sent", async () => {
    const h = host(true);
    const second = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      yield* sendGoat2ReplyOverride(wire, { threadId: "t1", text: "again", selection: SEL, threadProvider: "codex", clientRequestId: "ov-r1" });
      return yield* sendGoat2ReplyOverride(wire, { threadId: "t1", text: "again", selection: { instanceId: "codex", model: "gpt-5-nano" }, threadProvider: "codex", clientRequestId: "ov-r1" });
    }));
    expect(second.ok).toBe(false);
    expect(h.sent.filter((f) => f.type === "send_input")).toHaveLength(1);
  });

  it("a refused override keeps the hold: nothing is dropped", async () => {
    const h = host(true, (frame) => frame.type === "send_input"
      ? { type: "command_result", ok: false, error: { code: "unavailable", reason: "not_available", message: "no", retryable: false, details: { reason: "model_unavailable", selection: SEL } } }
      : { type: "command_result", ok: true });
    await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      return yield* sendGoat2ReplyOverride(wire, { threadId: "t1", text: "again", selection: SEL, threadProvider: "codex", requestId: "rq-1", clientRequestId: "ov-r1" });
    }));
    expect(h.sent.some((f) => f.type === "resolve_request")).toBe(false);
  });

  it("a send whose result is unknown keeps the hold and went out under the caller's stable clientRequestId", async () => {
    let dropNext = true;
    const h = makeHostDouble({
      subscriptions: { subscribe_host_status: [{ ...STATUS, botModelPolicy: true }] },
      onSend: (frame: { type: string }, io: { drop: () => void }) => { if (frame.type === "send_input" && dropNext) { dropNext = false; io.drop(); } },
    } as unknown as Parameters<typeof makeHostDouble>[0]);
    const first = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      return yield* sendGoat2ReplyOverride(wire, { threadId: "t1", text: "again", selection: SEL, threadProvider: "codex", requestId: "rq-1", clientRequestId: "ov-r1" });
    }));
    expect(first.ok).toBe(false);
    expect(h.sent.some((f) => f.type === "resolve_request")).toBe(false);
    expect(h.sent.filter((f) => f.type === "send_input").map((f) => (f as { clientRequestId: string }).clientRequestId)).toEqual(["ov-r1"]);
  });

  it("writes backups with update_bot only on a policy host; an empty list clears them", async () => {
    const off = host(false);
    const refused = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(off.socket);
      yield* wire.hello;
      return yield* writeGoat2BotBackups(wire, { botId: "main", approvedFallbacks: [] });
    }));
    expect(refused.ok).toBe(false);
    expect(off.sent.some((f) => f.type === "update_bot")).toBe(false);
    const on = host(true);
    const saved = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(on.socket);
      yield* wire.hello;
      return yield* writeGoat2BotBackups(wire, { botId: "main", approvedFallbacks: [] });
    }));
    expect(saved.ok).toBe(true);
    expect(on.sent.find((f) => f.type === "update_bot")).toMatchObject({ botId: "main", approvedFallbacks: [] });
  });

  it("watches a thread's refusal and tells listeners only when it changes", async () => {
    const h = host(true);
    await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      const methods = registerGoat2BotModelPolicyMethods();
      const seen: Array<string | null> = [];
      const watch = (yield* methods[GOAT2_BOT_MODEL_POLICY_METHODS.watchThread](wire, { threadId: "t1", onChange: (f: { refusal: { runId: string } | null }) => seen.push(f.refusal?.runId ?? null) })) as { stop: () => void };
      const refusedLines = [
        { type: "input.accepted", inputId: "i1", text: "hi" },
        { type: "run.started", runId: "r1", inputIds: ["i1"] },
        { type: "request.opened", requestId: "q1", runId: "r1", kind: "resend" },
        { type: "run.finished", runId: "r1", outcome: "failed", modelUnavailable: { reason: "offline", selection: SEL } },
      ];
      recordGoat2BotModelPolicyLines(wire, "t1", refusedLines);
      recordGoat2BotModelPolicyLines(wire, "t1", refusedLines);
      expect(getGoat2BotModelPolicyFacts(wire, "t1").refusal?.requestId).toBe("q1");
      recordGoat2BotModelPolicyLines(wire, "t1", [...refusedLines, { type: "request.resolved", requestId: "q1", outcome: "dropped" }]);
      watch.stop();
      recordGoat2BotModelPolicyLines(wire, "t1", refusedLines);
      expect(seen).toEqual(["r1", null]);
    }));
  });
});
