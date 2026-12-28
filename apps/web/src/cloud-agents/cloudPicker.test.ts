import { describe, expect, it } from "vitest";
import { FakeCloudAgents } from "../host/fakeCloudAgents.ts";
import { resolveEffortTrack } from "../providers/effortModel.ts";
import { needsYou } from "../providers/modelPickerStatus.tsx";
import type { MachineAccounts } from "./cloudOverviews.ts";
import { pickedAccount, pickedChoice, pickerEntries, pickerSelection, type PickerWords } from "./cloudPicker.ts";
import { NO_CHOICES } from "./cloudSpawn.ts";
import type { CloudTarget } from "./cloudTargets.ts";

const words: PickerWords = { defaultModel: (provider) => provider + "'s default model", defaultEffort: "Default", effort: "Effort", cloud: (provider) => provider + " Cloud" };
const demo: MachineAccounts = { machine: null, providers: new FakeCloudAgents().providers, status: "ready", message: null };
const work: CloudTarget = { providerId: "devinCloud", providerInstanceId: "devin-work", machine: null };
const entriesOf = (target: CloudTarget, accounts = [demo]) => {
  const entries = pickerEntries(accounts, target, words);
  if (!entries) throw new Error("still loading");
  return entries;
};
const modelsOf = (target: CloudTarget, accounts = [demo]) => entriesOf(target, accounts).find((entry) => entry.instanceId === "cloud:" + target.providerId + ":" + target.providerInstanceId)?.probe.models ?? [];

describe("the cloud accounts in the model picker", () => {
  it("lists the accounts a person can use now, and none of them asks for a set-up step", () => {
    const entries = entriesOf(work);
    expect(entries.map((entry) => entry.instanceId)).toEqual(["cloud:devinCloud:devin-work", "cloud:devinCloud:devin-personal", "cloud:grokCloud:grok", "cloud:grokCloud:grok-build", "cloud:antigravityCloud:antigravity"]);
    expect(entries.map((entry) => entry.cloudName)).toEqual(["Devin Cloud", "Devin Cloud", "Grok Cloud", "Grok Cloud", "Antigravity Cloud"]);
    expect(entries.map((entry) => needsYou(entry))).toEqual(entries.map(() => null));
  });

  it("keeps the chosen account when it was closed since", () => {
    expect(entriesOf({ ...work, providerInstanceId: "devin-old" }).map((entry) => entry.instanceId)).toContain("cloud:devinCloud:devin-old");
  });

  it("puts the provider's own choice first, also for an account that names no model", () => {
    expect(modelsOf(work).map((model) => model.name)).toEqual(["Devin's default model", "SWE-2", "SWE-2 Fast"]);
    expect(modelsOf({ providerId: "antigravityCloud", providerInstanceId: "antigravity", machine: null }).map((model) => model.name)).toEqual(["Antigravity's default model"]);
  });

  it("lists an account of a host that says nothing about what it can do", () => {
    const old: MachineAccounts = { ...demo, providers: [{ providerId: "codexCloud", available: true, accounts: [{ providerInstanceId: "codex", state: "ready" }] }] };
    expect(modelsOf({ providerId: "codexCloud", providerInstanceId: "codex", machine: null }, [old]).map((model) => model.name)).toEqual(["Codex's default model"]);
  });

  it("is loading until the machine answered, and lists what is known after a read that failed", () => {
    const there: CloudTarget = { ...work, machine: { nodeId: "n1", name: "Mac" } };
    expect(pickerEntries([demo], there, words)).toBeNull();
    const machine = { nodeId: "n1", name: "Mac" };
    expect(pickerEntries([demo, { machine, providers: [], status: "loading", message: null }], there, words)).toBeNull();
    expect(pickerEntries([demo, { ...demo, machine, status: "failed", message: "gone" }], there, words)?.length).toBe(5);
    expect(pickerEntries([demo, { machine, providers: [], status: "failed", message: "gone" }], there, words)).toEqual([]);
  });

  it("offers the efforts of the model on the picker's own scale, the provider's choice first", () => {
    const [byDefault, swe] = modelsOf(work);
    expect(resolveEffortTrack({ instanceId: "cloud:devinCloud:devin-work", model: byDefault!.slug }, byDefault)).toBeNull();
    const track = resolveEffortTrack({ instanceId: "cloud:devinCloud:devin-work", model: "swe-2" }, swe);
    expect([track?.index, track?.steps.map((step) => step.label)]).toEqual([0, ["Default", "low", "high"]]);
    const chosen = pickerSelection(work, { ...NO_CHOICES, model: "swe-2", effort: "high" });
    expect(resolveEffortTrack(chosen, swe)?.index).toBe(2);
  });
});

describe("what a pick means for the draft", () => {
  const from = pickerSelection(work, NO_CHOICES);
  const pick = (model: string, more: { readonly instanceId?: string; readonly effort?: string; readonly before?: string } = {}) =>
    pickedChoice(entriesOf(work), { ...NO_CHOICES, model: "swe-2", effort: more.before ?? null }, from, {
      instanceId: "cloud:devinCloud:" + (more.instanceId ?? "devin-work"), model, ...(more.effort ? { options: [{ id: "reasoningEffort", value: more.effort }] } : {}),
    });

  it("takes a model, an effort, and the provider's choice of either", () => {
    expect(pick("swe-2")).toEqual({ model: "swe-2", effort: null });
    expect(pick("swe-2", { effort: "high" })).toEqual({ model: "swe-2", effort: "high" });
    expect(pick("swe-2", { effort: "provider-default", before: "high" })).toEqual({ model: "swe-2", effort: null });
    expect(pick("provider-default", { before: "high" })).toEqual({ model: null, effort: null });
  });

  it("keeps an effort the next model has too, on the same account only", () => {
    expect(pick("swe-2", { before: "low" })).toEqual({ model: "swe-2", effort: "low" });
    expect(pick("swe-2-fast", { before: "low" })).toEqual({ model: "swe-2-fast", effort: null });
    expect(pick("swe-2", { instanceId: "devin-personal", before: "low" })).toEqual({ model: "swe-2", effort: null });
  });

  it("names the account on the same machine, and none that is gone", () => {
    const there = { nodeId: "n1", name: "Mac" };
    const next = pickerSelection({ ...work, providerInstanceId: "devin-personal" }, NO_CHOICES);
    expect(pickedAccount([demo, { ...demo, machine: there }], { ...work, machine: there }, next)).toMatchObject({ providerInstanceId: "devin-personal", machine: there });
    expect(pickedAccount([demo], work, { instanceId: "devin-work", model: "swe-2" })).toBeNull();
  });

  it("takes nothing that the account does not list", () => {
    expect(pick("gone")).toEqual({ model: null, effort: null });
    expect(pick("swe-2", { effort: "max" })).toEqual({ model: "swe-2", effort: null });
  });
});
