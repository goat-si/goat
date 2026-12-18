import { describe, expect, it } from "vitest";
import {
  applyEffortStep, applyOption, applySpeed, cycleSpeed, hasNonDefaultOption, remainingOptions, resolveEffortTrack, resolveSpeed,
  ULTRACODE_STEP,
} from "./effortModel.ts";
import { effortStepSelection } from "./ComposerEffortPopover.tsx";
import { stopAtRatio, stopForKey } from "./EffortSliders.tsx";
import type { Selection } from "./defaultSelection.ts";
import type { ServerProviderModel } from "./wire.ts";

type Descriptors = NonNullable<NonNullable<ServerProviderModel["capabilities"]>["optionDescriptors"]>;
const model = (descriptors: Descriptors): ServerProviderModel => ({ slug: "m", name: "M", isCustom: false, capabilities: { optionDescriptors: descriptors } });
const sel = (options: Selection["options"] = []): Selection => ({ instanceId: "p", model: "m", options });
const value = (s: Selection, id: string) => s.options?.find((o) => o.id === id)?.value;

const context: Descriptors[number] = { type: "select", id: "contextWindow", label: "Context", currentValue: "200k", options: [{ id: "200k", label: "200K", isDefault: true }, { id: "1m", label: "1M" }] };
const opus = model([
  { type: "select", id: "effort", label: "Reasoning", currentValue: "high", options: [{ id: "low", label: "Low" }, { id: "medium", label: "Medium" }, { id: "high", label: "High", isDefault: true }, { id: "xhigh", label: "Extra High" }] },
  { type: "boolean", id: "ultracode", label: "Ultracode", currentValue: false },
  { type: "boolean", id: "fastMode", label: "Fast Mode", currentValue: false },
  context,
]);
const astra = model([
  { type: "select", id: "reasoningEffort", label: "Reasoning", currentValue: "high", options: [{ id: "low", label: "Low" }, { id: "high", label: "High", isDefault: true }, { id: "ultra", label: "Ultra" }, { id: "persistent", label: "Persistent" }] },
  { type: "select", id: "serviceTier", label: "Speed", currentValue: "default", options: [{ id: "default", label: "Standard", isDefault: true }, { id: "fast", label: "Fast" }, { id: "ultrafast", label: "Ultrafast" }] },
  { type: "select", id: "cyberAccessProgram", label: "Cyber", currentValue: "standard", options: [{ id: "standard", label: "Standard", isDefault: true }, { id: "trusted", label: "Trusted" }] },
  { type: "boolean", id: "persistenceMode", label: "Persistence mode" },
]);
const cursor = model([
  { type: "boolean", id: "thinking", label: "Thinking", currentValue: true },
  { type: "boolean", id: "fastMode", label: "Fast Mode", currentValue: true },
  context,
]);
const haiku = model([]);

describe("effort track (v23 slider and fader)", () => {
  it("folds Claude's Ultracode switch in as the top step of the reasoning track", () => {
    const track = resolveEffortTrack(sel(), opus);
    expect(track?.steps.map((s) => s.id)).toEqual(["low", "medium", "high", "xhigh", ULTRACODE_STEP]);
    expect(track?.index).toBe(2);
    expect(resolveEffortTrack(sel([{ id: "effort", value: "low" }, { id: "ultracode", value: true }]), opus)?.index).toBe(4);
  });

  it("writes effort xhigh with ultracode on for the Ultracode step, and ultracode off for any lower step", () => {
    const top = applyEffortStep(sel(), opus, ULTRACODE_STEP);
    expect(value(top, "effort")).toBe("xhigh");
    expect(value(top, "ultracode")).toBe(true);
    const lower = applyEffortStep(top, opus, "medium");
    expect(value(lower, "effort")).toBe("medium");
    expect(value(lower, "ultracode")).toBe(false);
  });

  it("keeps Persistent out of the linear steps and leaves Persistent when the track moves", () => {
    expect(resolveEffortTrack(sel(), astra)?.steps.map((s) => s.id)).toEqual(["low", "high", "ultra"]);
    const persistent = sel([{ id: "reasoningEffort", value: "high" }, { id: "persistenceMode", value: true }]);
    const moved = effortStepSelection(persistent, astra, "ultra");
    expect(value(moved, "reasoningEffort")).toBe("ultra");
    expect(value(moved, "persistenceMode")).toBe(false);
    // Without Persistent the step changes only the effort.
    expect(value(effortStepSelection(sel(), astra, "low"), "persistenceMode")).toBeUndefined();
  });

  it("turns a thinking switch into a two-step Off / On track and leaves a model without reasoning trackless", () => {
    const track = resolveEffortTrack(sel(), cursor);
    expect(track?.kind).toBe("boolean");
    expect(track?.steps.map((s) => s.id)).toEqual(["off", "on"]);
    expect(track?.index).toBe(1);
    expect(value(applyEffortStep(sel(), cursor, "off"), "thinking")).toBe(false);
    expect(resolveEffortTrack(sel(), haiku)).toBeNull();
  });
});

describe("speed (rail bolt, popover corner, footer dropdown)", () => {
  it("reads a service tier with its levels and cycles Standard -> Fast -> Ultrafast -> Standard", () => {
    expect(resolveSpeed(sel(), astra)?.choices.map((c) => c.level)).toEqual(["standard", "fast", "ultrafast"]);
    const fast = cycleSpeed(sel(), astra);
    expect(value(fast, "serviceTier")).toBe("fast");
    const ultra = cycleSpeed(fast, astra);
    expect(value(ultra, "serviceTier")).toBe("ultrafast");
    expect(value(cycleSpeed(ultra, astra), "serviceTier")).toBe("default");
  });

  it("treats a fastMode switch as Standard | Fast, off until chosen", () => {
    const speed = resolveSpeed(sel(), cursor);
    expect(speed?.choices.map((c) => c.key)).toEqual(["standard", "fast"]);
    expect(speed?.index).toBe(0);
    expect(value(applySpeed(sel(), cursor, "fast"), "fastMode")).toBe(true);
    expect(resolveSpeed(sel(), haiku)).toBeNull();
  });
});

describe("remaining options (footer dropdowns, options sub-card)", () => {
  it("lists every option except reasoning, Ultracode, thinking, speed and Persistence mode", () => {
    expect(remainingOptions(sel(), opus).map((o) => o.id)).toEqual(["contextWindow"]);
    expect(remainingOptions(sel(), astra).map((o) => o.id)).toEqual(["cyberAccessProgram"]);
    expect(remainingOptions(sel(), cursor).map((o) => o.id)).toEqual(["contextWindow"]);
    expect(remainingOptions(sel(), haiku)).toEqual([]);
  });

  it("flags a non-default option for the options corner dot", () => {
    expect(hasNonDefaultOption(remainingOptions(sel(), opus))).toBe(false);
    const big = applyOption(sel(), opus, "contextWindow", "1m");
    expect(value(big, "contextWindow")).toBe("1m");
    expect(hasNonDefaultOption(remainingOptions(big, opus))).toBe(true);
  });
});

describe("slider geometry and keys", () => {
  it("snaps a pointer ratio to the nearest stop", () => {
    expect(stopAtRatio(-1, 5)).toBe(0);
    expect(stopAtRatio(0.49, 5)).toBe(2);
    expect(stopAtRatio(2, 5)).toBe(4);
    expect(stopAtRatio(0.7, 1)).toBe(0);
  });

  it("moves one stop per arrow or page key and jumps with Home and End", () => {
    expect(stopForKey("ArrowRight", 1, 4)).toBe(2);
    expect(stopForKey("ArrowUp", 3, 4)).toBe(3);
    expect(stopForKey("ArrowDown", 0, 4)).toBe(0);
    expect(stopForKey("Home", 2, 4)).toBe(0);
    expect(stopForKey("End", 0, 4)).toBe(3);
    expect(stopForKey("Enter", 0, 4)).toBeNull();
  });
});
