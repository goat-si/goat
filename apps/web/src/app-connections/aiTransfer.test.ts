import { describe, expect, it } from "vitest";
import type { ModelSelection } from "@goat2/contracts-rs";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { googleAppOf } from "./googleApps.ts";
import { aiTransfer, asksBeforeSignIn, hostAiTransfer, needsNewAgreement } from "./aiTransfer.ts";

const entry = (driver: string, auth: Record<string, unknown> = {}, instanceId = driver) => ({ driver, instanceId, displayName: driver, probe: { auth } }) as unknown as ServerProviderEntry;
const model = (instanceId: string, name: string) => ({ instanceId, model: name }) as ModelSelection;
const state = (policy: string, extra: Record<string, unknown> = {}) => ({ policy, providerId: "codex", providerInstanceId: "codex-1", planTier: "plus", fingerprint: "f1", ...extra });
const read = (raw: unknown) => aiTransfer(hostAiTransfer({ googleAiTransfer: raw }, null), null, [entry("codex", {}, "codex-1"), entry("cursor"), entry("antigravity")]);

describe("what the host says", () => {
  it("prefers the bot's own answer, then its provider's, then the computer's", () => {
    const snapshot = { googleAiTransfer: state("local_only"), googleAiTransferPerProvider: { "codex-1": state("commercial_or_api_confirm") }, googleAiTransferPerBot: { b1: state("personal_plan_confirm") } };
    expect(hostAiTransfer(snapshot, "b1", "codex-1")?.policy).toBe("personal_plan_confirm");
    expect(hostAiTransfer(snapshot, "b2", "codex-1")?.policy).toBe("commercial_or_api_confirm");
    expect(hostAiTransfer({ googleAiTransfer: state("local_only") }, "b2", "codex-1")?.policy).toBe("local_only");
    expect(hostAiTransfer({}, "b1")).toBeNull();
  });
  it("takes the computer's answer only for the AI it is about", () => {
    const unread = { policy: "unknown", fingerprint: null };
    for (const policy of ["local_only", "commercial_or_api_confirm", "personal_plan_confirm"]) {
      expect(hostAiTransfer({ googleAiTransfer: state(policy) }, "b2", "other")).toMatchObject(unread);
      expect(hostAiTransfer({ googleAiTransfer: state(policy, { providerInstanceId: undefined }) }, "b2", "codex-1")).toMatchObject(unread);
      expect(hostAiTransfer({ googleAiTransfer: state(policy), googleAiTransferPerBot: { b1: { policy: 7 } } }, "b1", "codex-1")).toMatchObject(unread);
    }
    expect(hostAiTransfer({ googleAiTransfer: state("local_only") }, "constructor", "toString")).toMatchObject(unread);
    // Something is there and cannot be read: the host decides, so nothing is sent on this window's word.
    expect(aiTransfer(hostAiTransfer({ googleAiTransfer: 7 }, "b1"), null, [])).toMatchObject({ rule: "personal", hostDecides: true, fingerprint: null });
  });
  it("keeps a computer-wide refusal that does not name its AI, and ignores one about another AI", () => {
    const refusal = (providerInstanceId: string | null) => hostAiTransfer({ googleAiTransfer: state("free_gemini_blocked", { providerInstanceId }) }, "b2", "codex-1");
    expect(aiTransfer(refusal(null), null, [])).toMatchObject({ rule: "blocked", paidKeyProvider: null });
    expect(refusal("antigravity")).toMatchObject({ policy: "unknown", fingerprint: null });
  });
  it("asks the fuller question for an unknown policy and for a lighter one without its provider or plan", () => {
    expect(read(state("something_new")).rule).toBe("personal");
    expect(read(state("commercial_or_api_confirm")).rule).toBe("commercial");
    for (const missing of ["providerId", "planTier"]) for (const policy of ["commercial_or_api_confirm", "local_only"]) expect(read(state(policy, { [missing]: null })).rule).toBe("personal");
  });
  it("refuses with the reason it was given, and never calls an unnamed reason a free Gemini key", () => {
    const reasons = { gemini_api_key_unverified_billing: "free_gemini", antigravity_personal_telemetry_unverified: "antigravity_personal", unverified_provider_training_policy: "provider_policy", gemini_key_not_ruled_out: "gemini_key_possible", unknown_provider_or_plan: "unknown", later_reason: "unknown" };
    for (const [reason, blocked] of Object.entries(reasons)) expect(read(state("free_gemini_blocked", { reason }))).toMatchObject({ rule: "blocked", blocked });
    expect(read(state("free_gemini_blocked"))).toMatchObject({ rule: "blocked", blocked: "unknown" });
    expect(read(state("free_gemini_blocked", { providerId: "cursor", providerInstanceId: "cursor", reason: "unverified_provider_training_policy" })).name).toBe("Cursor");
  });
  it("offers the paid key statement only for an unverified Gemini key the host accepts one for, with its exact provider", () => {
    const gemini = { providerId: "antigravity", providerInstanceId: "live-voice:gemini", reason: "gemini_api_key_unverified_billing", canAttestPaidGeminiKey: true };
    expect(read(state("free_gemini_blocked", gemini)).paidKeyProvider).toBe("live-voice:gemini");
    for (const less of [{ canAttestPaidGeminiKey: false }, { canAttestPaidGeminiKey: undefined }, { reason: "gemini_key_not_ruled_out" }, { fingerprint: null }, { providerInstanceId: null }]) {
      expect(read(state("free_gemini_blocked", { ...gemini, ...less })).paidKeyProvider).toBeNull();
    }
  });
});

describe("a host that says nothing yet", () => {
  it("asks, and still refuses what may be a free Gemini key", () => {
    const at = (driver: string, auth: Record<string, unknown>, name = "m") => aiTransfer(null, model(driver, name), [entry(driver, auth)]);
    expect(at("codex", { planTier: "plus" })).toMatchObject({ rule: "personal", hostDecides: false });
    expect(at("antigravity", { source: "byok_api_key" })).toMatchObject({ rule: "blocked", blocked: "free_gemini", paidKeyProvider: null });
    expect(at("opencode", {}, "google/gemini-3-pro")).toMatchObject({ rule: "blocked", blocked: "gemini_key_possible" });
    expect(at("pi", {}, "gemini-3-flash").rule).toBe("blocked");
    expect(at("opencode", {}, "openai/gpt-6.1").rule).toBe("personal");
    expect(aiTransfer(null, null, null)).toMatchObject({ rule: "personal", fingerprint: null });
  });
  it("tells one account or plan from another without keeping the address", () => {
    const at = (auth: Record<string, unknown>) => aiTransfer(null, model("codex", "m"), [entry("codex", auth)]).fingerprint;
    expect(at({ email: "a@b.c", planTier: "plus" })).not.toBe(at({ email: "a@b.c", planTier: "pro" }));
    expect(at({ email: "a@b.c" })).not.toContain("a@b.c");
  });
});

describe("asking again", () => {
  it("asks after a change, always for a refused AI, and every sign-in when it cannot tell AIs apart", () => {
    const personal = read(state("personal_plan_confirm"));
    expect([needsNewAgreement(personal, "f1"), needsNewAgreement(personal, "f0"), needsNewAgreement(personal, null)]).toEqual([false, true, true]);
    expect(needsNewAgreement(read(state("free_gemini_blocked")), "f1")).toBe(true);
    const unknown = read(state("personal_plan_confirm", { fingerprint: null }));
    expect([needsNewAgreement(unknown, "f1"), asksBeforeSignIn(unknown, "f1")]).toEqual([false, true]);
    expect(asksBeforeSignIn(read(state("local_only", { fingerprint: null })), null)).toBe(false);
  });
});

it("knows a Google app by its id or its address, never by a lookalike", () => {
  expect(googleAppOf("gmail", null)).toBe("gmail");
  expect(googleAppOf("my-mail", "https://gmailmcp.googleapis.com/mcp/v1")).toBe("gmail");
  for (const url of ["https://gmailmcp.googleapis.com.evil.dev/mcp", "https://mail.example.com/", "nonsense", null]) expect(googleAppOf("my-mail", url)).toBeNull();
});
