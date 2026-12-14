// v1 composer traits label (packages/client-runtime/src/modelTraits.ts buildTraitsTriggerDisplay @916b5ccc1b2) and
// withImplicitFastModeDefault (packages/shared/src/model.ts), on the wire descriptors the providers frame carries.
import { describe, expect, it } from "vitest";
import { selectableProviderOptionChoices, composerTraitsLabel, descriptorsWithSelection, findReasoningDescriptor, isReasoningSelect, modelSelectionsEqual, traitsTriggerLabel, withImplicitFastModeDefault, type ProviderOptionDescriptor } from "./modelTraits.ts";

const effort: ProviderOptionDescriptor = { type: "select", id: "reasoningEffort", label: "Reasoning", currentValue: "high",
  options: [{ id: "low", label: "Low" }, { id: "high", label: "High", isDefault: true }] };
const tier: ProviderOptionDescriptor = { type: "select", id: "serviceTier", label: "Service Tier", currentValue: "default",
  options: [{ id: "default", label: "Standard", isDefault: true }, { id: "priority", label: "Fast" }, { id: "ultrafast", label: "Ultrafast" }] };
const fastMode: ProviderOptionDescriptor = { type: "boolean", id: "fastMode", label: "Fast Mode", currentValue: true };
const label = (ds: ProviderOptionDescriptor[], options?: Array<{ id: string; value: string | boolean }>) =>
  traitsTriggerLabel(descriptorsWithSelection(ds, withImplicitFastModeDefault(ds, options)));

describe("composer traits label (v1 buildTraitsTriggerDisplay)", () => {
  it("keeps the legacy persistent effort out of ordinary steps and default labels", () => {
    if (effort.type !== "select") throw new Error("expected effort choices");
    const steps = selectableProviderOptionChoices({ ...effort, options: [...effort.options, { id: "persistent", label: "Persistent" }] });
    expect(steps).toEqual(effort.options);
    expect(label([effort, { type: "boolean", id: "persistenceMode", label: "Persistence mode" }])).toBe("High");
  });

  it("puts the speed after the reasoning step, and shows only the step on the standard tier", () => {
    expect(label([effort, tier])).toBe("High");
    expect(label([effort, tier], [{ id: "reasoningEffort", value: "low" }, { id: "serviceTier", value: "priority" }])).toBe("Low Fast");
    expect(label([effort, tier], [{ id: "serviceTier", value: "ultrafast" }])).toBe("High Ultrafast");
  });
  it("a Fast switch alone reads Normal or Fast; a provider default of on counts as off until chosen", () => {
    expect(label([fastMode])).toBe("Normal");
    expect(label([fastMode], [{ id: "fastMode", value: true }])).toBe("Fast");
    expect(label([effort, fastMode], [{ id: "fastMode", value: true }])).toBe("High Fast");
  });
  it("states Fast off in the persisted selection only when the model has a Fast switch", () => {
    expect(withImplicitFastModeDefault([effort, fastMode], [{ id: "reasoningEffort", value: "low" }]))
      .toEqual([{ id: "reasoningEffort", value: "low" }, { id: "fastMode", value: false }]);
    expect(withImplicitFastModeDefault([effort, tier], [{ id: "reasoningEffort", value: "low" }])).toEqual([{ id: "reasoningEffort", value: "low" }]);
  });
});

describe("composer chip label: GOAT 2 delta (owner 2026-11-29)", () => {
  const cyber: ProviderOptionDescriptor = { type: "select", id: "cyberAccessProgram", label: "Cyber Access", currentValue: "standard",
    options: [{ id: "standard", label: "Standard", isDefault: true }, { id: "daybreakBlue", label: "Daybreak Blue" }] };
  const chip = (ds: ProviderOptionDescriptor[], options?: Array<{ id: string; value: string | boolean }>) =>
    composerTraitsLabel(descriptorsWithSelection(ds, options));
  it("leaves out Cyber Access on its default Standard, where v1 shows it, and keeps a chosen program", () => {
    const pick = [{ id: "reasoningEffort", value: "low" }, { id: "serviceTier", value: "priority" }];
    expect(traitsTriggerLabel(descriptorsWithSelection([effort, tier, cyber], pick))).toBe("Low Fast \u00b7 Standard"); // v1
    expect(chip([effort, tier, cyber], pick)).toBe("Low Fast");
    expect(chip([effort, tier, cyber], [...pick, { id: "cyberAccessProgram", value: "daybreakBlue" }])).toBe("Low Fast \u00b7 Daybreak Blue");
  });
});

describe("modelSelectionsEqual (canonical order-insensitive equality)", () => {
  it("treats options arrays with identical entries in different orders as equal", () => {
    expect(
      modelSelectionsEqual(
        { instanceId: "codex", model: "gpt-6.1-sol", options: [{ id: "a", value: "1" }, { id: "b", value: "2" }] },
        { instanceId: "codex", model: "gpt-6.1-sol", options: [{ id: "b", value: "2" }, { id: "a", value: "1" }] },
      ),
    ).toBe(true);
    expect(
      modelSelectionsEqual(
        { instanceId: "codex", model: "gpt-6.1-sol", options: [{ id: "fastMode", value: true }, { id: "reasoningEffort", value: "high" }] },
        { instanceId: "codex", model: "gpt-6.1-sol", options: [{ id: "reasoningEffort", value: "high" }, { id: "fastMode", value: true }] },
      ),
    ).toBe(true);
  });

  it("treats absent, null, and empty options equally", () => {
    const base = { instanceId: "claudeAgent", model: "claude-sonnet-4-6" };
    expect(modelSelectionsEqual(base, { ...base, options: null })).toBe(true);
    expect(modelSelectionsEqual(base, { ...base, options: [] })).toBe(true);
    expect(modelSelectionsEqual({ ...base, options: null }, { ...base, options: [] })).toBe(true);
  });

  it("rejects mismatched instanceId, model, option values, lengths, or value types", () => {
    expect(modelSelectionsEqual({ instanceId: "codex", model: "m" }, { instanceId: "claudeAgent", model: "m" })).toBe(false);
    expect(modelSelectionsEqual({ instanceId: "codex", model: "m1" }, { instanceId: "codex", model: "m2" })).toBe(false);
    expect(
      modelSelectionsEqual(
        { instanceId: "codex", model: "m", options: [{ id: "a", value: "1" }] },
        { instanceId: "codex", model: "m", options: [{ id: "a", value: "2" }] },
      ),
    ).toBe(false);
    expect(
      modelSelectionsEqual(
        { instanceId: "codex", model: "m", options: [{ id: "fastMode", value: true }] },
        { instanceId: "codex", model: "m", options: [{ id: "fastMode", value: "true" }] },
      ),
    ).toBe(false);
    expect(
      modelSelectionsEqual(
        { instanceId: "codex", model: "m", options: [{ id: "a", value: "1" }] },
        { instanceId: "codex", model: "m", options: [{ id: "a", value: "1" }, { id: "b", value: "2" }] },
      ),
    ).toBe(false);
  });
});

describe("Pi thinking reasoning descriptor symmetry", () => {
  it("recognizes Pi thinking select descriptor as a reasoning slider control", () => {
    const piThinking: ProviderOptionDescriptor = {
      type: "select",
      id: "thinking",
      label: "Thinking",
      options: [
        { id: "off", label: "Off" },
        { id: "medium", label: "Medium", isDefault: true },
        { id: "high", label: "High" },
      ],
    };
    expect(isReasoningSelect(piThinking)).toBe(true);
    expect(findReasoningDescriptor([piThinking])?.id).toBe("thinking");
    expect(label([piThinking], [{ id: "thinking", value: "high" }])).toBe("High");
  });
});
