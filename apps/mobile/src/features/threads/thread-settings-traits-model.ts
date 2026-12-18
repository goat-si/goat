import {
  findReasoningDescriptor,
  resolveEffortStepIndex,
  selectableProviderOptionChoices,
} from "@goat2/client-runtime/model-traits";
import type { ModelSelection, ProviderOptionDescriptor } from "@goat2/contracts";
import { getProviderOptionCurrentLabel, getProviderOptionCurrentValue } from "@goat2/shared/model";

type SelectDescriptor = Extract<ProviderOptionDescriptor, { type: "select" }>;
type BooleanDescriptor = Extract<ProviderOptionDescriptor, { type: "boolean" }>;

/** The persistent effort lives on its own ∞ switch, never on the slider (@goat2/client/persistence). */
const PERSISTENT_EFFORT = "persistent";
const ULTRACODE = "ultracode";
/** The slider step id Ultracode takes when it is folded in as the rightmost step. */
export const ULTRACODE_STEP_ID = "__ultracode";
/** Ultracode was a Claude effort level that ran at Extra High (withLegacyUltracodeEffort). */
const ULTRACODE_EFFORT = "xhigh";

export type OptionChange = { readonly id: string; readonly value: string | boolean };

export type EffortStep = {
  readonly id: string;
  readonly label: string;
  readonly isDefault?: boolean | undefined;
};

export type SpeedLevel = "standard" | "fast" | "ultrafast";

export type SpeedChoice = {
  readonly id: string;
  readonly label: string;
  readonly description?: string | undefined;
  readonly level: SpeedLevel;
};

export type SpeedControl = {
  readonly descriptorId: string;
  readonly choices: ReadonlyArray<SpeedChoice>;
  readonly currentId: string;
  readonly level: SpeedLevel;
  /** The change that selects a choice by its id, or null for an unknown id. */
  readonly changeFor: (choiceId: string) => OptionChange | null;
};

export type EffortModel = {
  readonly reasoning: SelectDescriptor | null;
  readonly steps: ReadonlyArray<EffortStep>;
  readonly index: number;
  /** The Ultracode toggle folded into the slider as its last step, when the model has one. */
  readonly ultracode: BooleanDescriptor | null;
};

function speedLevelForLabel(label: string): SpeedLevel {
  if (label === "Ultrafast") return "ultrafast";
  if (label === "Fast") return "fast";
  return "standard";
}

function isSpeedTier(descriptor: ProviderOptionDescriptor): descriptor is SelectDescriptor {
  return (
    descriptor.type === "select" &&
    descriptor.id === "serviceTier" &&
    descriptor.options.some(({ label }) => label === "Fast" || label === "Ultrafast")
  );
}

/** The Fast switch or the Standard/Fast/Ultrafast tier, read the way the composer trigger reads it. */
export function resolveSpeedControl(
  descriptors: ReadonlyArray<ProviderOptionDescriptor>,
): SpeedControl | null {
  const tier = descriptors.find(isSpeedTier);
  if (tier) {
    const value = getProviderOptionCurrentValue(tier);
    const choices = tier.options.map((option) => ({
      id: option.id,
      label: option.label,
      description: option.description,
      level: speedLevelForLabel(option.label),
    }));
    const current =
      choices.find((choice) => choice.id === value) ??
      choices.find((choice) => choice.level === "standard") ??
      choices[0];
    if (!current) return null;
    return {
      descriptorId: tier.id,
      choices,
      currentId: current.id,
      level: current.level,
      changeFor: (choiceId) =>
        choices.some((choice) => choice.id === choiceId) ? { id: tier.id, value: choiceId } : null,
    };
  }
  const fast = descriptors.find(
    (descriptor): descriptor is BooleanDescriptor =>
      descriptor.id === "fastMode" && descriptor.type === "boolean",
  );
  if (!fast) return null;
  const on = fast.currentValue === true;
  return {
    descriptorId: fast.id,
    choices: [
      { id: "standard", label: "Standard", level: "standard" },
      { id: "fast", label: "Fast", level: "fast" },
    ],
    currentId: on ? "fast" : "standard",
    level: on ? "fast" : "standard",
    changeFor: (choiceId) =>
      choiceId === "fast" || choiceId === "standard"
        ? { id: fast.id, value: choiceId === "fast" }
        : null,
  };
}

/** The slider's steps: the model's ordinary efforts, then Ultracode when the model has the toggle. */
export function resolveEffortModel(input: {
  readonly descriptors: ReadonlyArray<ProviderOptionDescriptor>;
  readonly selectedValue: (descriptor: SelectDescriptor) => string | null;
}): EffortModel {
  const selects = input.descriptors.filter(
    (descriptor): descriptor is SelectDescriptor => descriptor.type === "select",
  );
  const reasoning = findReasoningDescriptor(selects);
  if (!reasoning) return { reasoning: null, steps: [], index: 0, ultracode: null };
  const choices = selectableProviderOptionChoices(reasoning).filter(
    (option) => option.id !== PERSISTENT_EFFORT,
  );
  const ultracode =
    input.descriptors.find(
      (descriptor): descriptor is BooleanDescriptor =>
        descriptor.id === ULTRACODE && descriptor.type === "boolean",
    ) ?? null;
  const steps: EffortStep[] = choices.map((option) => ({
    id: option.id,
    label: option.label,
    isDefault: option.isDefault,
  }));
  if (ultracode) steps.push({ id: ULTRACODE_STEP_ID, label: ultracode.label });
  const ordinaryIndex = resolveEffortStepIndex(
    { ...reasoning, options: choices },
    input.selectedValue(reasoning),
  );
  return {
    reasoning,
    steps,
    index: ultracode?.currentValue === true ? steps.length - 1 : ordinaryIndex,
    ultracode,
  };
}

/** What a slider step changes: the effort, and Ultracode on or off when the model folds it in. */
export function effortStepChanges(model: EffortModel, index: number): ReadonlyArray<OptionChange> {
  const step = model.steps[index];
  if (!step || !model.reasoning) return [];
  if (step.id === ULTRACODE_STEP_ID) {
    const effort = model.reasoning.options.some((option) => option.id === ULTRACODE_EFFORT)
      ? [{ id: model.reasoning.id, value: ULTRACODE_EFFORT }]
      : [];
    return [...effort, { id: ULTRACODE, value: true }];
  }
  return [
    { id: model.reasoning.id, value: step.id },
    ...(model.ultracode?.currentValue === true ? [{ id: ULTRACODE, value: false }] : []),
  ];
}

/** Options for the options menu: everything the slider and the Speed control do not drive. */
export function extraOptionDescriptors(input: {
  readonly descriptors: ReadonlyArray<ProviderOptionDescriptor>;
  readonly effort: EffortModel;
  readonly speed: SpeedControl | null;
}): ReadonlyArray<ProviderOptionDescriptor> {
  return input.descriptors.filter(
    (descriptor) =>
      descriptor !== input.effort.reasoning &&
      descriptor !== input.effort.ultracode &&
      descriptor.id !== input.speed?.descriptorId &&
      descriptor.id !== "persistenceMode",
  );
}

/**
 * The short summary on the options dropdown: the chosen values of the extra selects that differ
 * from their defaults (e.g. "1M"). Defaults stay out, so the footer never reads "Standard Standard".
 */
export function extraOptionsSummary(
  descriptors: ReadonlyArray<ProviderOptionDescriptor>,
  selection: ModelSelection | null,
  reported: ModelSelection | null,
): string {
  return descriptors
    .filter((descriptor): descriptor is SelectDescriptor => descriptor.type === "select")
    .filter((descriptor) => {
      const value = getProviderOptionCurrentValue(descriptor, selection, reported);
      return descriptor.options.find((option) => option.id === value)?.isDefault !== true;
    })
    .map((descriptor) => getProviderOptionCurrentLabel(descriptor, selection, reported))
    .filter((label): label is string => typeof label === "string" && label.length > 0)
    .slice(0, 2)
    .join(" · ");
}
