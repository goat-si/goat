// v1 composer traits label (packages/client-runtime/src/modelTraits.ts buildTraitsTriggerDisplay @916b5ccc1b2) and
// withImplicitFastModeDefault (packages/shared/src/model.ts), on the wire descriptors the providers frame carries.
import { describe, expect, it } from "vitest";
import { modelSelectionsEqual } from "./modelTraits.ts";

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
