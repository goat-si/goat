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

/** The descriptors with the selection's values as their current values (v1 getProviderOptionDescriptors with selections). */
export function descriptorsWithSelection(
  descriptors: ReadonlyArray<ProviderOptionDescriptor>,
  options: ReadonlyArray<OptionSelection> | null | undefined,
): ProviderOptionDescriptor[] {
  return descriptors.map((d) => {
    const v = options?.find((o) => o.id === d.id)?.value;
    if (d.type === "boolean") return typeof v === "boolean" ? { ...d, currentValue: v } : d;
    const chosen = typeof v === "string" && d.options.some((o) => o.id === v) ? v : d.currentValue ?? d.options.find((o) => o.isDefault)?.id;
    return chosen === undefined ? d : { ...d, currentValue: chosen };
  });
}

const currentSelectValue = (d: SelectDescriptor) => d.currentValue ?? d.options.find((o) => o.isDefault)?.id;

/**
 * v1 buildTraitsTriggerDisplay (packages/client-runtime/src/modelTraits.ts:107-188 @916b5ccc1b2), label only, on
 * descriptors that already carry the selection (descriptorsWithSelection): the reasoning step with the speed after it
 * ("Low Fast"), a Fast / Ultrafast service tier or a fastMode switch as the speed, "Normal" when only a speed option
 * exists and it is off. Ultrathink prompt control is not offered in GOAT 2's composer, so it is left out.
 */
export function traitsTriggerLabel(descriptors: ReadonlyArray<ProviderOptionDescriptor>): string {
  let fastModeFallbackLabel: string | null = null;
  let speedLabel: string | null = null;
  let reasoningLabelIndex = -1;
  const labels: string[] = [];
  for (const descriptor of descriptors) {
    if (descriptor.id === "persistenceMode") continue;
    if (descriptor.id === "fastMode" && descriptor.type === "boolean") {
      speedLabel = descriptor.currentValue === true ? "Fast" : null;
      fastModeFallbackLabel = speedLabel ?? "Normal";
      continue;
    }
    if (descriptor.id === "ultracode" && descriptor.type === "boolean") {
      if (descriptor.currentValue === true) labels.push(descriptor.label);
      continue;
    }
    if (descriptor.id === "serviceTier" && descriptor.type === "select") {
      const currentValue = currentSelectValue(descriptor);
      const fastTier = descriptor.options.find(({ label }) => label === "Fast");
      const ultrafastTier = descriptor.options.find(({ label }) => label === "Ultrafast");
      if (((fastTier || ultrafastTier) && currentValue === "default") || (fastTier && currentValue === fastTier.id) || (ultrafastTier && currentValue === ultrafastTier.id)) {
        speedLabel = ultrafastTier && currentValue === ultrafastTier.id ? "Ultrafast" : fastTier && currentValue === fastTier.id ? "Fast" : null;
        fastModeFallbackLabel = descriptor.options.find(({ id }) => id === currentValue)?.label ?? "Normal";
        continue;
      }
    }
    const label = descriptor.type === "boolean"
      ? `${descriptor.label} ${descriptor.currentValue === true ? "On" : "Off"}`
      : descriptor.options.find((o) => o.id === currentSelectValue(descriptor))?.label ?? (descriptor.id === "thinking" ? descriptor.label : null);
    if (typeof label === "string" && label.length > 0) {
      if (reasoningLabelIndex === -1 && isReasoningSelect(descriptor)) reasoningLabelIndex = labels.length;
      labels.push(label);
    }
  }
  if (labels.length === 0 && fastModeFallbackLabel !== null) return fastModeFallbackLabel;
  if (speedLabel) {
    if (reasoningLabelIndex >= 0) labels[reasoningLabelIndex] = `${labels[reasoningLabelIndex]} ${speedLabel}`;
    else labels.push(speedLabel);
  }
  return labels.join(" \u00b7 ");
}

/**
 * GOAT 2 delta on v1 (owner decision 2026-11-29, recorded in docs/PROVENANCE.md): the composer chip's label is v1's
 * traitsTriggerLabel without Codex's cyberAccessProgram while it is on its default (Standard), so a Codex chip reads
 * "Low Fast" where v1 reads "Low Fast · Standard". Only the label changes: the popover still shows Cyber Access and
 * turns still send the program.
 */
export function composerTraitsLabel(descriptors: ReadonlyArray<ProviderOptionDescriptor>): string {
  return traitsTriggerLabel(descriptors.filter((d) => {
    if (d.id !== "cyberAccessProgram" || d.type !== "select") return true;
    const value = currentSelectValue(d);
    return !(value === "standard" || d.options.find((o) => o.id === value)?.isDefault === true);
  }));
}
