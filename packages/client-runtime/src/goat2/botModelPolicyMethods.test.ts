// S5c-C2: the phone's bot model policy session methods against a host double: a one-reply model goes out only to a host
// whose host_status says botModelPolicy, drops the held input first and carries send_input.modelOverride under its own
// clientRequestId; backups are update_bot.approvedFallbacks on such a host only; refusals keep their ModelUnavailable.
import * as Effect from "effect/Effect";
import type * as Scope from "effect/Scope";
import { describe, expect, it } from "vite-plus/test";
import {
  GOAT2_BOT_MODEL_POLICY_METHODS,
  getGoat2BotModelPolicyFacts,
  goat2ReplyOverrideAttempt,
  recordGoat2BotModelPolicyLines,
  registerGoat2BotModelPolicyMethods,
  resendGoat2HeldInput,
  sendGoat2ReplyOverride,
  writeGoat2BotBackups,
} from "./botModelPolicyMethods.ts";
import { BOT_CHAT_UNAVAILABLE, pinReplyOverrideOwner } from "../goatBot/availability.ts";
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

  it.each([true, false])("retires the attempt and first reading only on confirmed resolution (%s)", async resolved => {
    const h = host(true, frame => frame.type === "resolve_request" && !resolved
      ? { type: "command_result", ok: false, error: {
          code: "unavailable", reason: "not_available", message: "held", retryable: false,
        } }
      : { type: "command_result", ok: true });
    const clientRequestId = "ov-resolution-" + resolved;
    const threadId = "machine";
    const next = { clusterId: "cluster", nodeId: "hub", generation: "2", rosterRevision: "3" };
    await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      const result = yield* sendGoat2ReplyOverride(wire, {
        threadId, text: "again", selection: SEL, threadProvider: "codex", requestId: "hold", clientRequestId,
      });
      expect(result.ok).toBe(resolved);
      expect(pinReplyOverrideOwner(threadId, clientRequestId, () => next)).toEqual(resolved ? next : undefined);
      expect(goat2ReplyOverrideAttempt(wire, clientRequestId)).toEqual(resolved ? null : SEL);
    }));
  });

  it("fences a relayed override and never changes its owner on retry", async () => {
    const h = host(true, frame => frame.type === "list_bots"
      ? { type: "command_result", ok: true, value: { bots: [{
          botId: "mapped", role: "main", name: "Hub", purpose: "", sessionThreadId: "home",
          face: { shape: "circle", color: "gray", goat: true }, defaultModelSelection: SEL,
        }] } }
      : { type: "command_result", ok: true });
    const expectedPoolOwner = { clusterId: "cluster", nodeId: "hub", generation: "1", rosterRevision: "3" };
    await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      const input = { threadId: "goat2-remote:hub:home", text: "again", selection: SEL, threadProvider: "codex",
        clientRequestId: "ov-hub", requestId: "hold" };
      const send = (generation: string) => sendGoat2ReplyOverride(wire, {
        ...input, botChat: { expectedPoolOwner: { ...expectedPoolOwner, generation },
          accepts: bots => bots.some(bot => bot.sessionThreadId === input.threadId) },
      });
      expect((yield* send("1")).ok).toBe(true);
      expect((yield* send("2")).ok).toBe(false);
    }));
    expect(h.sent.filter(f => f.type === "send_input" || f.type === "resolve_request")).toMatchObject([
      { type: "send_input", threadId: "home", machine: { nodeId: "hub" }, expectedPoolOwner },
      { type: "resolve_request", threadId: "home", machine: { nodeId: "hub" }, outcome: "dropped" },
    ]);
  });

  it("keeps an empty first reading and scopes the same request ID to its logical thread", () => {
    const owner = { clusterId: "cluster", nodeId: "hub", generation: "1", rosterRevision: "3" };
    const request = "ov-environment";
    expect(pinReplyOverrideOwner("one", request, () => undefined)).toBeUndefined();
    expect(pinReplyOverrideOwner("two", request, () => owner)).toEqual(owner);
    expect(pinReplyOverrideOwner("one", request, () => owner)).toBeUndefined();
    expect(pinReplyOverrideOwner("two", request, () => null)).toEqual(owner);
    expect(pinReplyOverrideOwner("goat2-remote:hub:two", request, () => null)).toEqual(owner);
  });

  it("pins a refused override across replacement wires and permits only the original owner", async () => {
    const input = { threadId: "goat2-remote:hub:home", text: "again", selection: SEL, threadProvider: "codex",
      clientRequestId: "ov-reconnect", requestId: "hold" };
    const attempt = async (generation: string) => {
      const h = host(true, frame => frame.type === "list_bots"
        ? { type: "command_result", ok: true, value: { bots: [{
            botId: "mapped", role: "main", name: "Hub", purpose: "", sessionThreadId: "home",
            face: { shape: "circle", color: "gray", goat: true }, defaultModelSelection: SEL,
          }] } }
        : { type: "command_result", ok: false, error: {
            code: "unavailable", reason: "not_available", message: "held", retryable: false,
          } });
      const result = await run(Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(h.socket);
        yield* wire.hello;
        return yield* sendGoat2ReplyOverride(wire, { ...input, botChat: {
          expectedPoolOwner: { clusterId: "cluster", nodeId: "hub", generation, rosterRevision: "3" },
          accepts: bots => bots.some(bot => bot.sessionThreadId === input.threadId),
        } });
      }));
      return { result, frames: h.sent.filter(f => f.type === "send_input" || f.type === "resolve_request") };
    };
    const first = await attempt("1");
    expect(first.frames).toMatchObject([{ type: "send_input", clientRequestId: input.clientRequestId }]);
    expect(await attempt("2")).toEqual({
      result: { ok: false, message: BOT_CHAT_UNAVAILABLE, unavailable: null }, frames: [],
    });
    expect((await attempt("1")).frames).toMatchObject([{ type: "send_input", clientRequestId: input.clientRequestId }]);
  });

  it("keeps a held reply when the Hub route is unavailable", async () => {
    const h = host(true);
    const result = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      const input = { threadId: "chat", text: "again", selection: SEL, threadProvider: "codex",
        clientRequestId: "ov-hub", requestId: "hold", botChat: null };
      return yield* sendGoat2ReplyOverride(wire, input);
    }));
    expect(result.ok).toBe(false);
    expect(h.sent.filter(f => f.type === "send_input" || f.type === "resolve_request")).toEqual([]);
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

  it.each(["resend", "projection"])("retires a held pin after confirmation by %s", async path => {
    const h = host(true);
    const threadId = "home";
    const runId = "resolved-" + path;
    const clientRequestId = "bot-model-override:" + runId;
    await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      yield* wire.hello;
      const lines = [
        { type: "run.started", runId, inputIds: [] },
        { type: "request.opened", requestId: "hold", runId, kind: "resend" },
        { type: "run.finished", runId, modelUnavailable: { reason: "offline", selection: SEL } },
      ];
      recordGoat2BotModelPolicyLines(wire, threadId, lines);
      const pin = () => pinReplyOverrideOwner(threadId, clientRequestId, () => undefined);
      expect(pinReplyOverrideOwner(threadId, clientRequestId, () => null)).toBeNull();
      recordGoat2BotModelPolicyLines(wire, threadId, [...lines, { type: "request.resolved", requestId: "other" }]);
      expect(pin()).toBeNull();
      if (path === "resend") {
        expect((yield* resendGoat2HeldInput(wire, { threadId, requestId: "hold" })).ok).toBe(true);
      } else {
        recordGoat2BotModelPolicyLines(wire, threadId, [...lines, { type: "request.resolved", requestId: "hold" }]);
      }
      expect(pin()).toBeUndefined();
    }));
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
