import type { ProviderOptionDescriptor } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  ULTRACODE_STEP_ID,
  effortStepChanges,
  extraOptionDescriptors,
  extraOptionsSummary,
  resolveEffortModel,
  resolveSpeedControl,
} from "./thread-settings-traits-model";

type SelectDescriptor = Extract<ProviderOptionDescriptor, { type: "select" }>;

const astraEffort: SelectDescriptor = {
  type: "select",
  id: "reasoningEffort",
  label: "Reasoning",
  options: [
    { id: "low", label: "Low" },
    { id: "medium", label: "Medium", isDefault: true },
    { id: "high", label: "High" },
    { id: "xhigh", label: "Extra High" },
    // An older catalog still listing the mode as an effort: never a slider step.
    { id: "persistent", label: "Persistent" },
  ],
  currentValue: "high",
};
const serviceTier: SelectDescriptor = {
  type: "select",
  id: "serviceTier",
  label: "Service Tier",
  options: [
    { id: "default", label: "Standard", isDefault: true },
    { id: "fast", label: "Fast", description: "1.5x faster" },
    { id: "ultrafast", label: "Ultrafast", description: "Even faster, more expensive" },
  ],
  currentValue: "ultrafast",
};
const claudeEffort: SelectDescriptor = {
  type: "select",
  id: "effort",
  label: "Effort",
  options: [
    { id: "low", label: "Low" },
    { id: "medium", label: "Medium" },
    { id: "high", label: "High", isDefault: true },
    { id: "xhigh", label: "Extra High" },
    { id: "max", label: "Max" },
  ],
  currentValue: "max",
};
const contextWindow: SelectDescriptor = {
  type: "select",
  id: "contextWindow",
  label: "Context window",
  options: [
    { id: "200k", label: "200K", isDefault: true },
    { id: "1m", label: "1M" },
  ],
  currentValue: "1m",
};
const ultracode = (on: boolean): ProviderOptionDescriptor => ({
  type: "boolean",
  id: "ultracode",
  label: "Ultracode",
  currentValue: on,
});
const fastMode = (on: boolean): ProviderOptionDescriptor => ({
  type: "boolean",
  id: "fastMode",
  label: "Fast Mode",
  currentValue: on,
});
const currentValue = (descriptor: SelectDescriptor) => descriptor.currentValue ?? null;

describe("resolveEffortModel", () => {
  it("keeps Persistent off the GPT-6.3 Astra slider: it has its own ∞ switch", () => {
    const model = resolveEffortModel({ descriptors: [astraEffort], selectedValue: currentValue });
    expect(model.steps.map((step) => step.id)).toEqual(["low", "medium", "high", "xhigh"]);
    expect(model.index).toBe(2);
    expect(model.ultracode).toBeNull();
  });

  it("folds Claude Ultracode in as the rightmost step and puts the thumb there while it is on", () => {
    const off = resolveEffortModel({
      descriptors: [claudeEffort, ultracode(false)],
      selectedValue: currentValue,
    });
    expect(off.steps.map((step) => step.label)).toEqual([
      "Low",
      "Medium",
      "High",
      "Extra High",
      "Max",
      "Ultracode",
    ]);
    expect(off.steps.at(-1)?.id).toBe(ULTRACODE_STEP_ID);
    expect(off.index).toBe(4);
    const on = resolveEffortModel({
      descriptors: [claudeEffort, ultracode(true)],
      selectedValue: currentValue,
    });
    expect(on.index).toBe(5);
  });

  it("gives a model without reasoning levels no steps, so the sheet draws the quiet Off track", () => {
    const model = resolveEffortModel({ descriptors: [fastMode(false)], selectedValue: currentValue });
    expect(model).toEqual({ reasoning: null, steps: [], index: 0, ultracode: null });
  });
});

describe("effortStepChanges", () => {
  const model = resolveEffortModel({
    descriptors: [claudeEffort, ultracode(false)],
    selectedValue: currentValue,
  });

  it("runs Ultracode at Extra High, the level the old Ultracode effort ran at", () => {
    expect(effortStepChanges(model, 5)).toEqual([
      { id: "effort", value: "xhigh" },
      { id: "ultracode", value: true },
    ]);
  });

  it("turns Ultracode off when an ordinary step is picked while it is on", () => {
    const on = resolveEffortModel({
      descriptors: [claudeEffort, ultracode(true)],
      selectedValue: currentValue,
    });
    expect(effortStepChanges(on, 2)).toEqual([
      { id: "effort", value: "high" },
      { id: "ultracode", value: false },
    ]);
    expect(effortStepChanges(model, 1)).toEqual([{ id: "effort", value: "medium" }]);
  });

  it("changes nothing for a step the model does not have", () => {
    expect(effortStepChanges(model, 9)).toEqual([]);
  });
});

describe("resolveSpeedControl", () => {
  it("reads the Codex tier as Standard, Fast and Ultrafast", () => {
    const speed = resolveSpeedControl([astraEffort, serviceTier]);
    expect(speed?.choices.map((choice) => [choice.label, choice.level])).toEqual([
      ["Standard", "standard"],
      ["Fast", "fast"],
      ["Ultrafast", "ultrafast"],
    ]);
    expect(speed?.level).toBe("ultrafast");
    expect(speed?.changeFor("fast")).toEqual({ id: "serviceTier", value: "fast" });
    expect(speed?.changeFor("warp")).toBeNull();
  });

  it("reads the Claude Fast switch as Standard and Fast", () => {
    const speed = resolveSpeedControl([claudeEffort, fastMode(true)]);
    expect(speed?.choices.map((choice) => choice.label)).toEqual(["Standard", "Fast"]);
    expect(speed?.level).toBe("fast");
    expect(speed?.changeFor("standard")).toEqual({ id: "fastMode", value: false });
  });

  it("has no Speed control for a model without one", () => {
    expect(resolveSpeedControl([claudeEffort, contextWindow])).toBeNull();
  });
});

it("leaves only the options the slider and Speed do not drive for the options menu", () => {
  const descriptors = [claudeEffort, ultracode(false), fastMode(false), contextWindow];
  const effort = resolveEffortModel({ descriptors, selectedValue: currentValue });
  const extras = extraOptionDescriptors({
    descriptors,
    effort,
    speed: resolveSpeedControl(descriptors),
  });
  expect(extras.map((descriptor) => descriptor.id)).toEqual(["contextWindow"]);
  expect(extraOptionsSummary(extras, null, null)).toBe("1M");
  // A Codex access program left at its default never repeats "Standard" beside Speed.
  const atDefault: SelectDescriptor = {
    type: "select",
    id: "cyberAccessProgram",
    label: "Access program",
    options: [
      { id: "standard", label: "Standard", isDefault: true },
      { id: "trusted", label: "Trusted" },
    ],
    currentValue: "standard",
  };
  expect(extraOptionsSummary([atDefault, { ...contextWindow, currentValue: "200k" }], null, null)).toBe("");
  expect(extraOptionsSummary([{ ...atDefault, currentValue: "trusted" }], null, null)).toBe("Trusted");
});
