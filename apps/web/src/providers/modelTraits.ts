// v1 model-trait helpers the effort slider uses, copied verbatim from goat 916b5ccc1b2
// packages/client-runtime/src/modelTraits.ts (isReasoningControl, isReasoningSelect, selectableProviderOptionChoices,
// findReasoningDescriptor, resolveEffortStepIndex, effortStepFraction) and state/threadExecution.ts
// (REASONING_EFFORT_OPTION_IDS), typed on the wire's ProviderOptionDescriptor. Kept here because the lifted module
// pulls v1's package graph into the GOAT 2 type check.
import type { ServerProviderModel } from "./wire.ts";

export type ProviderOptionDescriptor = NonNullable<NonNullable<ServerProviderModel["capabilities"]>["optionDescriptors"]>[number];
type SelectDescriptor = Extract<ProviderOptionDescriptor, { type: "select" }>;

export const REASONING_EFFORT_OPTION_IDS: ReadonlyArray<string> = [
  "reasoningEffort",
  "effort",
  "reasoning",
  "variant",
  "reasoning_effort",
  "thinking_level",
  "thought_level",
];
const REASONING_SELECT_DESCRIPTOR_IDS = new Set(REASONING_EFFORT_OPTION_IDS);

export function isReasoningControl(descriptor: ProviderOptionDescriptor): boolean {
  return (
    (descriptor.type === "select" && descriptor.role === "reasoning") ||
    REASONING_SELECT_DESCRIPTOR_IDS.has(descriptor.id)
  );
}

export function isReasoningSelect(descriptor: ProviderOptionDescriptor): descriptor is SelectDescriptor {
  return descriptor.type === "select" && isReasoningControl(descriptor);
}

// Prompt-injected levels such as Ultrathink still work when typed, but pickers do not offer them.
export function selectableProviderOptionChoices(descriptor: SelectDescriptor) {
  return descriptor.options.filter((option) => !descriptor.promptInjectedValues?.includes(option.id));
}

/** The reasoning select the effort slider drives, or null when the model has none. */
export function findReasoningDescriptor(selectDescriptors: ReadonlyArray<SelectDescriptor>): SelectDescriptor | null {
  return selectDescriptors.find((descriptor) => isReasoningSelect(descriptor) && descriptor.options.length > 1) ?? null;
}

/** The slider step for a selected value, falling back to the provider default, then the first. */
export function resolveEffortStepIndex(descriptor: SelectDescriptor, selectedValue: string | null): number {
  const choices = selectableProviderOptionChoices(descriptor);
  const selected = choices.findIndex((option) => option.id === selectedValue);
  if (selected >= 0) return selected;
  return Math.max(0, choices.findIndex((option) => option.isDefault));
}

/** Where a step sits along the edge-aligned track, from 0 (first) to 1 (last); dots and thumb share it. */
export function effortStepFraction(index: number, stepCount: number): number {
  return stepCount > 1 ? index / (stepCount - 1) : 0;
}

