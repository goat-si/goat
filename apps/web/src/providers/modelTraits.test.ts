// Reasoning and speed controls on the wire descriptors the providers frame carries.
import { describe, expect, it } from "vitest";
import { findReasoningDescriptor, isReasoningSelect, modelSelectionsEqual, selectableProviderOptionChoices, withImplicitFastModeDefault, type ProviderOptionDescriptor } from "./modelTraits.ts";

const effort: Extract<ProviderOptionDescriptor, { type: "select" }> = { type: "select", id: "reasoningEffort", label: "Reasoning", currentValue: "high",
  options: [{ id: "low", label: "Low" }, { id: "high", label: "High", isDefault: true }] };
const fastMode: ProviderOptionDescriptor = { type: "boolean", id: "fastMode", label: "Fast Mode", currentValue: true };

describe("reasoning and speed controls", () => {
  it("keeps the legacy persistent effort out of the offered steps", () => {
    expect(selectableProviderOptionChoices({ ...effort, options: [...effort.options, { id: "persistent", label: "Persistent" }] })).toEqual(effort.options);
  });

  it("states Fast off in the persisted selection only when the model has a Fast switch", () => {
    const low = [{ id: "reasoningEffort", value: "low" }];
    expect(withImplicitFastModeDefault([effort, fastMode], low)).toEqual([...low, { id: "fastMode", value: false }]);
    expect(withImplicitFastModeDefault([effort], low)).toEqual(low);
  });

  it("recognizes Pi's thinking select as a reasoning slider control", () => {
    const piThinking: ProviderOptionDescriptor = { type: "select", id: "thinking", label: "Thinking",
      options: [{ id: "off", label: "Off" }, { id: "medium", label: "Medium", isDefault: true }] };
    expect(isReasoningSelect(piThinking)).toBe(true);
    expect(isReasoningSelect(fastMode)).toBe(false);
    expect(findReasoningDescriptor([piThinking])?.id).toBe("thinking");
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
