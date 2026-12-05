import { describe, expect, it } from "vite-plus/test";
import { ProviderDriverKind, type ProviderOptionDescriptor } from "@goat/contracts";
import {
  buildTraitsTriggerDisplay,
  effortStepFraction,
  findReasoningDescriptor,
  getDescriptorStringValue,
  resolveEffortStepIndex,
} from "./modelTraits.ts";

function selectDescriptor(
  id: string,
  options: ReadonlyArray<{ id: string; label: string; isDefault?: boolean }>,
  currentValue: string,
): Extract<ProviderOptionDescriptor, { type: "select" }> {
  return { id, label: id, type: "select", options: [...options], currentValue };
}

function serviceTierDescriptor(
  currentValue: "default" | "priority" | "ultrafast" | "flex",
): Extract<ProviderOptionDescriptor, { type: "select" }> {
  return {
    id: "serviceTier",
    label: "Service Tier",
    type: "select",
    options: [
      { id: "default", label: "Standard", isDefault: true },
      { id: "priority", label: "Fast" },
      { id: "ultrafast", label: "Ultrafast" },
      { id: "flex", label: "Flex" },
    ],
    currentValue,
  };
}

const EFFORT = selectDescriptor(
  "reasoningEffort",
  [
    { id: "high", label: "High" },
    { id: "max", label: "Max" },
  ],
  "high",
);

const CONTEXT_WINDOW = selectDescriptor(
  "contextWindow",
  [
    { id: "200k", label: "200k" },
    { id: "1m", label: "1M" },
  ],
  "1m",
);

it("identifies Pi's advertised service tier as its speed", () => {
  const display = buildTraitsTriggerDisplay({
    provider: ProviderDriverKind.make("pi"),
    descriptors: [serviceTierDescriptor("priority")],
    primarySelectDescriptorId: null,
    ultrathinkPromptControlled: false,
  });
  expect(display.speedLabel).toBe("Fast");
});

it.each([
  { currentValue: undefined, defaultValue: undefined, value: null, label: "Thinking" },
  { currentValue: undefined, defaultValue: "high", value: "high", label: "High" },
  { currentValue: "low", defaultValue: undefined, value: "low", label: "Low" },
  { currentValue: "max", defaultValue: "high", value: "max", label: "Max" },
  { id: "effort", currentValue: undefined, defaultValue: undefined, value: null, label: "" },
])("labels thinking without inventing a selection: $label", (input) => {
  const descriptor: Extract<ProviderOptionDescriptor, { type: "select" }> = {
    id: input.id ?? "thinking",
    label: "Thinking",
    type: "select",
    options: ["low", "high", "max"].map((id) => ({
      id,
      label: id[0]!.toUpperCase() + id.slice(1),
      ...(id === input.defaultValue ? { isDefault: true } : {}),
    })),
    ...(input.currentValue ? { currentValue: input.currentValue } : {}),
  };
  expect(
    buildTraitsTriggerDisplay({
      provider: ProviderDriverKind.make("pi"),
      descriptors: [descriptor],
      primarySelectDescriptorId: descriptor.id,
      ultrathinkPromptControlled: false,
    }).label,
  ).toBe(input.label);
  expect(getDescriptorStringValue(descriptor)).toBe(input.value);
});

describe("effort slider", () => {
  const steps = selectDescriptor(
    "effort",
    [
      { id: "low", label: "Low" },
      { id: "medium", label: "Medium", isDefault: true },
      { id: "high", label: "High" },
      { id: "ultrathink", label: "Ultrathink" },
    ],
    "",
  );

  it("drives the reasoning select even when context window comes first", () => {
    expect(findReasoningDescriptor([CONTEXT_WINDOW, EFFORT])).toBe(EFFORT);
  });

  it("recognizes an agent-named reasoning control", () => {
    const descriptor = { ...EFFORT, id: "thought_level", role: "reasoning" as const };
    expect(findReasoningDescriptor([CONTEXT_WINDOW, descriptor])).toBe(descriptor);
  });

  it("hides the slider for models without a reasoning choice", () => {
    expect(findReasoningDescriptor([CONTEXT_WINDOW, serviceTierDescriptor("default")])).toBeNull();
    expect(
      findReasoningDescriptor([
        selectDescriptor("effort", [{ id: "high", label: "High" }], "high"),
      ]),
    ).toBeNull();
  });

  it("places the thumb on the selected step, then the provider default", () => {
    expect(resolveEffortStepIndex(steps, "ultrathink")).toBe(3);
    expect(resolveEffortStepIndex(steps, null)).toBe(1);
    expect(resolveEffortStepIndex(steps, "retired")).toBe(1);
    expect(
      resolveEffortStepIndex(
        selectDescriptor(
          "effort",
          [
            { id: "a", label: "A" },
            { id: "b", label: "B" },
          ],
          "",
        ),
        null,
      ),
    ).toBe(0);
  });

  it("keeps prompt-injected levels out of the slider's indices", () => {
    const descriptor = { ...steps, promptInjectedValues: ["ultrathink"] };
    expect(resolveEffortStepIndex(descriptor, "ultrathink")).toBe(1);
    expect(resolveEffortStepIndex(descriptor, "high")).toBe(2);
    const middleInjected = {
      ...steps,
      promptInjectedValues: ["medium"],
    };
    expect(resolveEffortStepIndex(middleInjected, "high")).toBe(1);
  });

  it("spreads dots and thumb stops edge to edge", () => {
    expect([0, 1, 2, 3].map((index) => effortStepFraction(index, 4))).toEqual([0, 1 / 3, 2 / 3, 1]);
    expect(effortStepFraction(0, 1)).toBe(0);
  });
});

it("localizes reasoning, speed and context separately in the composer summary", () => {
  const labels: Record<string, string> = { Medium: "中", Fast: "快速", Standard: "标准" };
  const display = buildTraitsTriggerDisplay({
    provider: ProviderDriverKind.make("codex"),
    descriptors: [
      selectDescriptor("reasoningEffort", [{ id: "medium", label: "Medium" }], "medium"),
      serviceTierDescriptor("priority"),
      selectDescriptor("contextWindow", [{ id: "default", label: "Standard" }], "default"),
    ],
    primarySelectDescriptorId: "reasoningEffort",
    ultrathinkPromptControlled: false,
    localizeLabel: (value) => labels[value] ?? value,
  });
  expect(display.label).toBe("中 快速 · 标准");
  expect(display.speedLabel).toBe("Fast");
});
