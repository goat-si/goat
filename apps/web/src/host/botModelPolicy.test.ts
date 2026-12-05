// S5c-C2: the client half of the S5c-C1b bot model policy wire (packages/contracts-rs/src/botModelPolicy.ts) and the
// HostClient gate that sends send_input.modelOverride only to a host advertising host_status.botModelPolicy.
import { describe, expect, it } from "vitest";
import {
  approvedFallbacksFields,
  approvedFallbacksProblem,
  confirmedExecution,
  executionCaptionParts,
  modelDockPlan,
  modelOverrideFields,
  parseActualExecution,
  parseModelUnavailable,
  policyThreadFacts,
  providerConsent,
  replyModelOverride,
  replyOverrideCandidates,
} from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

const SEL = { instanceId: "codex", model: "gpt-5" };

describe("bot model policy wire helpers", () => {
  it("reads a refusal only when its shape is right, keeping reasons this build does not know", () => {
    expect(parseModelUnavailable({ reason: "offline", selection: SEL, checkedAt: "2026-12-01T00:00:00Z" })).toEqual({ reason: "offline", selection: SEL, checkedAt: "2026-12-01T00:00:00Z" });
    expect(parseModelUnavailable({ reason: "brand_new", selection: SEL })?.reason).toBe("brand_new");
    expect(parseModelUnavailable({ reason: "offline" })).toBeNull();
    expect(parseModelUnavailable({ reason: "", selection: SEL })).toBeNull();
    expect(parseModelUnavailable("not_available")).toBeNull();
  });

  it("never presents the requested model as what ran: unknown facts stay unknown", () => {
    const ae = parseActualExecution({ requested: { instanceId: "codex", model: "gpt-5-pro" }, provider: { status: "confirmed", value: "codex" }, model: { status: "unknown" }, options: { status: "unknown" }, machine: { status: "confirmed", value: "n1" } });
    expect(ae).not.toBeNull();
    expect(confirmedExecution(ae!)).toEqual({ model: null, provider: "codex", machine: "n1", fallback: null });
    expect(executionCaptionParts(ae!, { provider: (id) => id.toUpperCase(), machine: (n) => "mac-" + n })).toEqual(["CODEX", "mac-n1"]);
    expect(parseActualExecution({ requested: SEL, provider: { status: "confirmed" }, model: { status: "unknown" }, options: { status: "unknown" }, machine: { status: "unknown" } })).toBeNull();
  });

  it("finds the newest refused run while its resend request is open, and forgets it once answered or superseded", () => {
    const lines = [
      { type: "input.accepted", inputId: "i1", text: "hello" },
      { type: "run.started", runId: "r1", inputIds: ["i1"] },
      { type: "request.opened", requestId: "q1", runId: "r1", kind: "resend" },
      { type: "run.finished", runId: "r1", outcome: "failed", modelUnavailable: { reason: "model_unavailable", selection: SEL } },
    ];
    expect(policyThreadFacts(lines).refusal).toMatchObject({ runId: "r1", requestId: "q1", inputs: [{ inputId: "i1", text: "hello", extras: false }] });
    expect(policyThreadFacts([...lines, { type: "request.resolved", requestId: "q1", outcome: "dropped" }]).refusal).toBeNull();
    expect(policyThreadFacts([...lines, { type: "run.started", runId: "r2", inputIds: [] }]).refusal).toBeNull();
    expect(policyThreadFacts([{ type: "run.finished", runId: "r1", outcome: "failed" }]).refusal).toBeNull();
    // A held input outside the loaded lines counts as not resendable.
    const partial = lines.map((l) => (l.type === "run.started" ? { ...l, inputIds: ["i1", "i0"] } : l));
    expect(policyThreadFacts(partial).refusal?.inputs).toEqual([{ inputId: "i1", text: "hello", extras: false }, { inputId: "i0", text: "", extras: true }]);
  });

  it("writes modelOverride and approvedFallbacks only for a host that runs the policy", () => {
    const o = replyModelOverride(SEL, "codex");
    expect(modelOverrideFields(true, o)).toEqual({ modelOverride: { selection: SEL } });
    expect(modelOverrideFields(false, o)).toEqual({});
    expect(modelOverrideFields(null, o)).toEqual({});
    expect(approvedFallbacksFields(true, [])).toEqual({ approvedFallbacks: [] });
    expect(approvedFallbacksFields(false, [])).toEqual({});
    expect(approvedFallbacksFields(null, [{ selection: SEL }])).toEqual({});
  });

  it("another provider for one reply needs matching one_reply consent", () => {
    const other = { instanceId: "claudeAgent", model: "claude-opus-5-5" };
    expect(replyModelOverride(other, "codex")).toBeNull();
    expect(replyModelOverride(other, "codex", providerConsent("codex", other, "bot_fallback", new Date()))).toBeNull();
    const consent = providerConsent("codex", other, "one_reply", new Date("2026-12-05T00:00:00Z"));
    expect(replyModelOverride(other, "codex", consent)).toEqual({ selection: other, consent: { fromProvider: "codex", selection: other, consentedAt: "2026-12-05T00:00:00.000Z", scope: "one_reply" } });
  });

  it("checks backup lists as the host does: four at most, no duplicates, consent for another provider", () => {
    const bot = { instanceId: "codex", model: "gpt-6.1-sol" };
    const same = (m: string) => ({ selection: { instanceId: "codex", model: m } });
    expect(approvedFallbacksProblem(bot, [])).toBeNull();
    expect(approvedFallbacksProblem(bot, [same("a"), same("b"), same("c"), same("d")])).toBeNull();
    expect(approvedFallbacksProblem(bot, [same("a"), same("b"), same("c"), same("d"), same("e")])).toBe("too_many");
    expect(approvedFallbacksProblem(bot, [same("a"), same("a")])).toBe("duplicate");
    expect(approvedFallbacksProblem(bot, [same("gpt-6.1-sol")])).toBe("same_as_bot");
    const other = { instanceId: "claudeAgent", model: "claude-opus-5-5" };
    expect(approvedFallbacksProblem(bot, [{ selection: other }])).toBe("consent_missing");
    expect(approvedFallbacksProblem(bot, [{ selection: other, consent: providerConsent("claudeAgent", other, "bot_fallback", new Date()) }])).toBe("consent_missing");
    expect(approvedFallbacksProblem(bot, [{ selection: other, consent: providerConsent("codex", other, "bot_fallback", new Date()) }])).toBeNull();
  });

  it("offers one-reply models on the same provider only", () => {
    const refused = { reason: "model_unavailable", selection: SEL };
    expect(replyOverrideCandidates(refused, [{ selection: { instanceId: "claudeAgent", model: "x" } }, { selection: { instanceId: "codex", model: "gpt-5-mini" } }], ["gpt-5", "gpt-5-nano"]))
      .toEqual([{ instanceId: "codex", model: "gpt-5-mini" }, { instanceId: "codex", model: "gpt-5-nano" }]);
    const opts = { reason: "options_unsupported", selection: { ...SEL, options: [{ id: "reasoningEffort", value: "xhigh" }, { id: "fast", value: true }] }, unsupportedOptions: ["reasoningEffort"] };
    expect(replyOverrideCandidates(opts, [], ["gpt-5-nano"])).toEqual([{ instanceId: "codex", model: "gpt-5", options: [{ id: "fast", value: true }] }]);
  });

  it("plans one action per cause and holds the draft only while checking or offline", () => {
    const plan = (reason: string, canOverride = true) => modelDockPlan({ kind: "refusal", unavailable: { reason, selection: SEL } }, { canOverride, hasMachine: false });
    expect(plan("unauthenticated")).toMatchObject({ primary: "sign_in", secondary: null, holdsDraft: false });
    expect(plan("model_unavailable")).toMatchObject({ primary: "use_for_reply", secondary: "view_models" });
    expect(plan("model_unavailable", false)).toMatchObject({ primary: "view_models", secondary: null });
    expect(plan("unknown")).toMatchObject({ variant: "unknown", holdsDraft: true });
    expect(plan("something_new")).toMatchObject({ variant: "refusal_other", primary: "view_models" });
    expect(modelDockPlan({ kind: "machine_offline", machineName: "m", lastCheckedAt: null }, { canOverride: false, hasMachine: true })).toMatchObject({ primary: "reconnect_machine", holdsDraft: true });
    // C1b offline = the provider is off or its check failed: a fresh check, never Reconnect machine.
    expect(modelDockPlan({ kind: "refusal", unavailable: { reason: "offline", selection: SEL } }, { canOverride: false, hasMachine: true })).toMatchObject({ primary: "check_again" });
  });
});

class Scripted implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  send(f: ClientFrame) { this.sent.push(f); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => { this.frames.delete(cb); }; }
  onState() { return () => {}; }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
  close() {}
}

function connected() {
  const transport = new Scripted();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const cards = transport.sent.find((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
  transport.emit({ type: "card_changed", subId: cards.subId, card: { id: "t1", kind: "bot", title: "GOAT", projectId: null, botId: "main", parent: null, engine: { providerInstanceId: "codex", modelSelection: SEL, runtimeMode: "full-access", cwd: "/" }, engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, waiting: 0, total: 0 }, followUpMode: "queue", archivedAt: null, updatedAt: "2026-12-01T00:00:00Z", epoch: "e1", appliedSeq: 1, cardSeq: 1 } } as unknown as HostFrame);
  transport.emit({ type: "cards_caught_up", subId: cards.subId, cursor: { epoch: "e1", cardSeq: 1 } } as HostFrame);
  const status = (extra: Record<string, unknown>) => {
    const sub = transport.sent.find((f) => f.type === "subscribe_host_status") as Extract<ClientFrame, { type: "subscribe_host_status" }>;
    transport.emit({ type: "host_status", subId: sub.subId, pressure: { level: "normal" }, disk: { totalBytes: 1, freeBytes: 1 }, admission: { running: 0, starting: 0 }, ...extra } as unknown as HostFrame);
  };
  return { transport, client, status };
}

describe("HostClient one-reply override gate", () => {
  const override = { selection: { instanceId: "codex", model: "gpt-5-mini" } };

  it("waits for host_status, then sends modelOverride to a host with the policy", () => {
    const { transport, client, status } = connected();
    client.sendMessage({ threadId: "t1", botId: "main" }, "again", "followup", undefined, undefined, override);
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);
    status({ botModelPolicy: true });
    const sent = transport.sent.filter((f) => f.type === "send_input");
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ text: "again", modelOverride: override });
    client.close();
  });

  it("refuses the override on a host without the policy rather than letting it answer on the thread's model", () => {
    const { transport, client, status } = connected();
    status({});
    const entry = client.sendMessage({ threadId: "t1", botId: "main" }, "again", "followup", undefined, undefined, override);
    expect(transport.sent.some((f) => f.type === "send_input")).toBe(false);
    const failed = client.getSnapshot().outbox.find((e) => e.clientRequestId === entry.clientRequestId);
    expect(failed).toMatchObject({ status: "failed" });
    expect(failed?.error).toContain("can't switch the model for one reply");
    client.close();
  });

  it("a plain message never carries modelOverride, and a refusal's ModelUnavailable details stay on the entry", () => {
    const { transport, client, status } = connected();
    status({ botModelPolicy: true });
    const entry = client.sendMessage({ threadId: "t1", botId: "main" }, "plain", "followup");
    const frame = transport.sent.find((f) => f.type === "send_input") as Extract<ClientFrame, { type: "send_input" }>;
    expect(frame).not.toHaveProperty("modelOverride");
    transport.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unavailable", reason: "not_available", message: "gpt-5 is not available", retryable: false, details: { reason: "model_unavailable", selection: SEL } } } as unknown as HostFrame);
    expect(client.getSnapshot().outbox.find((e) => e.clientRequestId === entry.clientRequestId)?.modelUnavailable).toEqual({ reason: "model_unavailable", selection: SEL });
    client.close();
  });
});
