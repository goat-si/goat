// v1 composer traits label (packages/client-runtime/src/modelTraits.ts buildTraitsTriggerDisplay @916b5ccc1b2) and
// withImplicitFastModeDefault (packages/shared/src/model.ts), on the wire descriptors the providers frame carries.
import { describe, expect, it } from "vitest";
import { composerTraitsLabel, descriptorsWithSelection, traitsTriggerLabel, withImplicitFastModeDefault, type ProviderOptionDescriptor } from "./modelTraits.ts";

const effort: ProviderOptionDescriptor = { type: "select", id: "reasoningEffort", label: "Reasoning", currentValue: "high",
  options: [{ id: "low", label: "Low" }, { id: "high", label: "High", isDefault: true }] };
const tier: ProviderOptionDescriptor = { type: "select", id: "serviceTier", label: "Service Tier", currentValue: "default",
  options: [{ id: "default", label: "Standard", isDefault: true }, { id: "priority", label: "Fast" }, { id: "ultrafast", label: "Ultrafast" }] };
const fastMode: ProviderOptionDescriptor = { type: "boolean", id: "fastMode", label: "Fast Mode", currentValue: true };
const label = (ds: ProviderOptionDescriptor[], options?: Array<{ id: string; value: string | boolean }>) =>
  traitsTriggerLabel(descriptorsWithSelection(ds, withImplicitFastModeDefault(ds, options)));

describe("composer traits label (v1 buildTraitsTriggerDisplay)", () => {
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
