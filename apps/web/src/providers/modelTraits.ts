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
  "thinking",
  "thinking_level",
  "thinkingLevel",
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
  return descriptor.options.filter((option) => !descriptor.promptInjectedValues?.includes(option.id)
    && !(descriptor.id === "reasoningEffort" && option.id === "persistent"));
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

type OptionSelection = { readonly id: string; readonly value: string | boolean };

export interface ModelSelectionLike {
  readonly instanceId: string;
  readonly model: string;
  readonly options?: ReadonlyArray<OptionSelection> | null | undefined;
}

function canonicalModelSelectionOptions(
  options: ReadonlyArray<OptionSelection> | null | undefined,
): Array<OptionSelection> {
  if (!options || options.length === 0) return [];
  return [...options].sort((left, right) => {
    if (left.id !== right.id) return left.id < right.id ? -1 : 1;
    const leftType = typeof left.value;
    const rightType = typeof right.value;
    if (leftType !== rightType) return leftType < rightType ? -1 : 1;
    const leftStr = String(left.value);
    const rightStr = String(right.value);
    return leftStr === rightStr ? 0 : leftStr < rightStr ? -1 : 1;
  });
}

/**
 * Canonical order-insensitive structural comparison of two ModelSelection values (mirrors v1
 * packages/shared/src/model.ts modelSelectionsEqual, treating absent/null/empty options equally).
 */
export function modelSelectionsEqual(left: ModelSelectionLike, right: ModelSelectionLike): boolean {
  if (left.instanceId !== right.instanceId || left.model !== right.model) {
    return false;
  }
  const leftOptions = canonicalModelSelectionOptions(left.options);
  const rightOptions = canonicalModelSelectionOptions(right.options);
  if (leftOptions.length !== rightOptions.length) {
    return false;
  }
  return leftOptions.every(
    (entry, index) => entry.id === rightOptions[index]?.id && entry.value === rightOptions[index]?.value,
  );
}

/**
 * v1 withImplicitFastModeDefault (packages/shared/src/model.ts @916b5ccc1b2): a model with a fastMode switch counts as
 * Fast off unless the selection says otherwise (Cursor reports fastMode true as its default), so the persisted
 * selection matches what the picker shows.
 */
export function withImplicitFastModeDefault(
  descriptors: ReadonlyArray<ProviderOptionDescriptor>,
  options: ReadonlyArray<OptionSelection> | null | undefined,
): ReadonlyArray<OptionSelection> | undefined {
  if (options?.some((o) => o.id === "fastMode")) return options ?? undefined;
  if (!descriptors.some((d) => d.type === "boolean" && d.id === "fastMode")) return options ?? undefined;
  return [...(options ?? []), { id: "fastMode", value: false }];
}
