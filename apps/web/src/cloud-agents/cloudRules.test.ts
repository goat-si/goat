import { describe, expect, it } from "vitest";
import type { CloudAgentAccountAccess, CloudAgentCapabilities, CloudAgentProviderOverview, CloudAgentRepoResult } from "@goat2/contracts-rs";
import { FakeCloudAgents } from "../host/fakeCloudAgents.ts";
import { gateView, pageUrl } from "./cloudGate.ts";
import { asksProvider, canCheck, cloudState, cloudSteps } from "./cloudLifecycle.ts";
import { currentChoices, limitCents, NO_CHOICES, presetFacts, spawnInput } from "./cloudSpawn.ts";
import { accountRows, accountStanding, canPickAccount, capabilitiesOf, connectRows, defaultCloudTarget, offersCloud, switchRows, type MachineOverview } from "./cloudTargets.ts";

const overview = (providers: ReadonlyArray<CloudAgentProviderOverview>, machine: MachineOverview["machine"] = null): MachineOverview => ({ machine, providers });
const demo = overview(new FakeCloudAgents().providers);
const devin = (accounts: CloudAgentAccountAccess[], selectedInstanceId: string): MachineOverview =>
  overview([{ providerId: "devinCloud", available: true, accounts, selectedInstanceId }]);
const can = (patch: Partial<CloudAgentCapabilities>): CloudAgentCapabilities => ({
  operatingSystems: [], vmPresets: [], models: [], githubAccess: "provider_app", steer: false, sleep: false, keepAwake: false, spendingLimit: false, resourceSamples: false, ...patch,
});
const gate = (...access: string[]) => gateView({ repoResults: access.map((entry): CloudAgentRepoResult => ({ access: entry, visibility: "private", actionUrl: "https://github.com/apps/devin" })) });

describe("which account a start uses", () => {
  it("proposes the host's own choice while it is open", () => {
    expect(defaultCloudTarget([demo])).toEqual({ providerId: "devinCloud", providerInstanceId: "devin-work", machine: null });
  });

  it.each([
    ["paused", { providerInstanceId: "a", state: "closed", health: { status: "closed", closedReason: "paused" } }],
    ["cooling down", { providerInstanceId: "a", state: "ready", health: { status: "cooldown" } }],
    ["closed by its health although its state says ready", { providerInstanceId: "a", state: "ready", health: { status: "closed" } }],
    ["without its key", { providerInstanceId: "a", state: "credential_missing" }],
    ["in a state this version does not know", { providerInstanceId: "a", state: "under_review" }],
  ] as const)("never proposes an account that is %s, even when the host names it", (_name, account) => {
    expect(defaultCloudTarget([devin([account as CloudAgentAccountAccess], "a")])).toBeNull();
  });

  it("lets a person pick an account at its limit and no closed one", () => {
    expect(canPickAccount(accountStanding({ providerInstanceId: "a", state: "ready", health: { status: "cooldown" } }))).toBe(true);
    expect(canPickAccount("closed")).toBe(false);
    expect(canPickAccount("credential_missing")).toBe(false);
  });

  it("goes by what the account can do before what its provider can", () => {
    const own = can({ steer: false, send: false });
    const grok = overview([{ providerId: "grokCloud", available: true, capabilities: can({ steer: true }), accounts: [
      { providerInstanceId: "keyed", state: "ready" }, { providerInstanceId: "signed-in", state: "ready", capabilities: own }] }]);
    const of = (providerInstanceId: string) => capabilitiesOf([grok], { providerId: "grokCloud", providerInstanceId, machine: null });
    expect(of("keyed")).toEqual(can({ steer: true }));
    expect(of("signed-in")).toEqual(own);
    // An account that is gone goes by its provider.
    expect(of("gone")).toEqual(can({ steer: true }));
  });

  it("offers to connect a provider without an account, and hides one this host cannot start", () => {
    expect(connectRows(demo).map((row) => row.providerId)).toEqual(["codexCloud"]);
    expect(accountRows(demo).some((row) => row.target.providerId === "claudeCloud")).toBe(false);
    expect(offersCloud(overview([{ providerId: "claudeCloud", available: false, accounts: [] }]))).toBe(false);
  });

  it("switches only to accounts a person can pick, those that reach everything first", () => {
    const suggest = (providerInstanceId: string, coversAll: boolean) => ({ providerId: "devinCloud", providerInstanceId, coversAll, missingRepos: coversAll ? [] : ["github.com/a/b"] });
    expect(switchRows([demo], null, [suggest("devin-old", true), suggest("devin-work", false), suggest("devin-personal", true)]).map((entry) => entry.row.account)).toEqual(["Personal", "Work"]);
  });
});

describe("what the check means for Send", () => {
  it.each([
    ["accessible", "start"], ["reauth_or_install_needed", "blocked"], ["sso_authorization_required", "blocked"], ["org_mismatch_or_restricted", "blocked"],
    ["no_github_remote", "blocked"], ["scratch_only", "blocked"], ["branch_not_on_remote", "handoff"], ["unknown_unverified", "confirm"], ["a_later_answer", "confirm"], ["toString", "confirm"],
  ])("%s is %s", (access, verdict) => { expect(gate(access).verdict).toBe(verdict); });

  it("lets the most limiting repository decide, and an empty answer starts nothing by itself", () => {
    expect(gate("accessible", "sso_authorization_required").verdict).toBe("blocked");
    expect(gateView({ repoResults: [] }).verdict).toBe("confirm");
  });

  it("opens only plain https pages", () => {
    expect(pageUrl("https://cursor.com/agents/bc-1")).toBe("https://cursor.com/agents/bc-1");
    for (const url of ["http://github.com/apps/devin", "https://user:pw@github.com/apps/devin", "javascript:alert(1)", "", undefined]) expect(pageUrl(url)).toBeNull();
    const view = gateView({ repoResults: [{ access: "reauth_or_install_needed", visibility: "private", actionUrl: "http://github.com/apps/devin" }] });
    expect(view.actions).toEqual(["check_again"]);
  });
});

describe("a session's state and steps", () => {
  const all = can({ steer: true, sleep: true, keepAwake: true, spendingLimit: true });
  const steps = (lifecycle: string, capabilities: CloudAgentCapabilities | null = all, more = {}) => cloudSteps({ lifecycle, sessionId: "s", ...more }, capabilities);

  it("names all ten states and any later one", () => {
    for (const state of ["submitting", "booting", "running", "waiting_input", "budget_paused", "pr_ready", "sleeping", "expired", "failed", "unknown"]) {
      expect(cloudState(state).label).not.toBe("cloudAgents.state.other");
    }
    expect(cloudState("hibernating")).toEqual({ label: "cloudAgents.state.other", tone: "quiet" });
  });

  it("asks the provider only about a session that works", () => {
    const asked = ["submitting", "booting", "running", "waiting_input", "budget_paused", "pr_ready", "sleeping", "expired", "failed", "unknown", "hibernating"].filter(asksProvider);
    expect(asked).toEqual(["submitting", "booting", "running"]);
  });

  it("offers each step with its reverse", () => {
    expect(steps("running").steps).toEqual(["keepAwake", "sleep", "stop"]);
    expect(steps("running", all, { keepAwake: true }).steps).toEqual(["cancelKeepAwake", "sleep", "stop"]);
    expect(steps("sleeping")).toEqual({ steps: ["wake", "stop"], message: "wake" });
    expect(steps("budget_paused")).toEqual({ steps: ["raiseBudgetAndResume", "stop"], message: null });
  });

  it("offers nothing the provider does not support", () => {
    expect(steps("running", can({}))).toEqual({ steps: ["stop"], message: null });
    // Devin and Grok wake through a message only.
    expect(steps("sleeping", can({}))).toEqual({ steps: ["stop"], message: "wake" });
    expect(steps("budget_paused", can({})).steps).toEqual(["stop"]);
  });

  it("offers no message and no stop where the account cannot send them", () => {
    const signedIn = can({ send: false, stop: false });
    for (const state of ["booting", "running", "waiting_input", "pr_ready", "budget_paused", "sleeping"]) {
      expect(steps(state, signedIn)).toEqual({ steps: [], message: null });
      expect(steps(state, can({ ...all, send: false })).message).toBeNull();
      expect(steps(state, can({ ...all, stop: false })).steps).not.toContain("stop");
    }
  });

  it("offers a check only where it can bring something new", () => {
    const at = { lifecycle: "sleeping", sessionId: "p", url: "https://example.com" };
    expect(canCheck(at, all)).toBe(true);
    expect(canCheck({ lifecycle: "submitting" }, all)).toBe(false);
    expect(canCheck(at, can({ readStatus: false }))).toBe(false);
    expect(canCheck({ ...at, lifecycle: "unknown" }, all)).toBe(true);
    expect(canCheck({ lifecycle: "unknown", sessionId: "p" }, all)).toBe(false);
  });

  it("takes a message for a session whose provider reports no state, and says that it may start the machine", () => {
    expect(steps("not_reported")).toEqual({ steps: [], message: "wake" });
    expect(steps("not_reported", can({ send: false, stop: false }))).toEqual({ steps: [], message: null });
    expect(cloudSteps({ lifecycle: "not_reported" }, all)).toEqual({ steps: [], message: null });
    expect(cloudState("not_reported").tone).toBe("quiet");
    expect(asksProvider("not_reported")).toBe(false);
  });

  it("offers nothing on a session that ended or was never confirmed", () => {
    for (const state of ["expired", "failed", "unknown", "submitting"]) expect(steps(state)).toEqual({ steps: [], message: null });
    expect(cloudSteps({ lifecycle: "running" }, all)).toEqual({ steps: [], message: null });
  });
});

describe("the start request", () => {
  const capabilities = can({
    models: [{ id: "swe-2", efforts: ["low", "high"] }, { id: "plain", efforts: [] }], operatingSystems: ["linux", "plan9"],
    vmPresets: [{ id: "gpu", label: "GPU", cpus: 8, memoryGb: 64, diskGb: 400, gpu: "A10G" }], spendingLimit: true,
  });
  const target = { providerId: "devinCloud", providerInstanceId: "devin-work", machine: null } as const;
  const base = { target, prompt: "Fix it\nand test", repos: [], capabilities };

  it("sends the host's own strings and always names the account", () => {
    expect(spawnInput({ ...base, choices: { model: "swe-2", effort: "high", vmPreset: "gpu", operatingSystem: "plan9", limit: "2.50" } })).toEqual({
      providerId: "devinCloud", providerInstanceId: "devin-work", prompt: "Fix it\nand test", repos: [], title: "Fix it",
      model: "swe-2", effort: "high", vmPreset: "gpu", operatingSystem: "plan9", maxCostCents: 250,
    });
  });

  it("drops a choice the provider no longer offers", () => {
    const stale = { model: "gone", effort: "high", vmPreset: "gone", operatingSystem: "macos", limit: "5" };
    expect(currentChoices(stale, capabilities)).toEqual({ ...NO_CHOICES, limit: "5" });
    expect(currentChoices({ ...stale, model: "plain" }, can({ ...capabilities, spendingLimit: false }))).toEqual({ ...NO_CHOICES, model: "plain" });
    expect(currentChoices(stale, null)).toEqual(NO_CHOICES);
  });

  it.each(["claudeCloud", "codexCloud", "grokCloud", "devinCloud", "antigravityCloud"] as const)("%s sends the model and effort of its own account, and no effort another model has", (providerId) => {
    const shared = can({ models: [{ id: "shared", efforts: ["low"] }] });
    const own = can({ models: [{ id: "big", label: "Big", efforts: ["low", "max"] }, { id: "small", efforts: ["low"] }, { id: "plain", efforts: [] }] });
    const machine = overview([{ providerId, available: true, capabilities: shared, accounts: [{ providerInstanceId: "a", state: "ready", capabilities: own }, { providerInstanceId: "b", state: "ready" }] }]);
    const sent = (account: string, model: string | null, effort: string | null) => {
      const target = { providerId, providerInstanceId: account, machine: null };
      const start = spawnInput({ target, prompt: "Go", repos: [], choices: { ...NO_CHOICES, model, effort }, capabilities: capabilitiesOf([machine], target) });
      return [start.model, start.effort];
    };
    expect(sent("a", "big", "max")).toEqual(["big", "max"]);
    expect(sent("a", "small", "max")).toEqual(["small", undefined]);
    expect(sent("a", "plain", "low")).toEqual(["plain", undefined]);
    // Without a model the provider decides both.
    expect(sent("a", null, "low")).toEqual([undefined, undefined]);
    // The other account may not use that model.
    expect(sent("b", "big", "max")).toEqual([undefined, undefined]);
    expect(sent("b", "shared", "low")).toEqual(["shared", "low"]);
  });

  it("reads an amount in dollars", () => {
    expect(["", " ", "5", "$2.50", "2,5", "0.01"].map(limitCents)).toEqual([null, null, 500, 250, 250, 1]);
    for (const text of ["0", "0.00", "-1", "1.234", "five", "1e3", "999999999"]) expect(limitCents(text)).toBe("invalid");
  });

  it("says what a machine has, GPU and disk included", () => {
    const [preset] = capabilities.vmPresets;
    expect(preset && presetFacts(preset, (gb) => gb + " GB disk")).toBe("8 vCPU · 64 GB · 400 GB disk · A10G");
  });
});
