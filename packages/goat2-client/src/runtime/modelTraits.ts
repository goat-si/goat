// Shared wire-typed model-trait helpers used by the composer effort slider and selection comparison.
// Replaces the forked apps/web/src/providers/modelTraits.ts so Web and client logic share one implementation.
import type { ProviderOptionDescriptor } from "@goat2/contracts-rs";
import { PROVIDER_REASONING_OPTION_IDS } from "../providerManifest.ts";

export type SelectProviderOptionDescriptor = Extract<ProviderOptionDescriptor, { type: "select" }>;

const REASONING_SELECT_DESCRIPTOR_IDS = new Set(
  PROVIDER_REASONING_OPTION_IDS.map((id) => id.toLowerCase()),
);

export function isReasoningControl(descriptor: ProviderOptionDescriptor): boolean {
  return (
    (descriptor.type === "select" && descriptor.role === "reasoning") ||
    REASONING_SELECT_DESCRIPTOR_IDS.has(descriptor.id.toLowerCase())
  );
}

export function isReasoningSelect(
  descriptor: ProviderOptionDescriptor,
): descriptor is SelectProviderOptionDescriptor {
  return descriptor.type === "select" && isReasoningControl(descriptor);
}

// Prompt-injected levels such as Ultrathink still work when typed, but pickers do not offer them.
export function selectableProviderOptionChoices(descriptor: SelectProviderOptionDescriptor) {
  return descriptor.options.filter(
    (option) =>
      !descriptor.promptInjectedValues?.includes(option.id) &&
      !(
        descriptor.id.toLowerCase() === "reasoningeffort" &&
        option.id.toLowerCase() === "persistent"
      ),
  );
}

export function findReasoningDescriptor(
  selectDescriptors: ReadonlyArray<SelectProviderOptionDescriptor>,
): SelectProviderOptionDescriptor | null {
  return (
    selectDescriptors.find(
      (descriptor) =>
        isReasoningSelect(descriptor) && selectableProviderOptionChoices(descriptor).length > 1,
    ) ?? null
  );
}

/** The slider step for a selected value, falling back to the provider default, then the first. */
export function resolveEffortStepIndex(
  descriptor: SelectProviderOptionDescriptor,
  selectedValue: string | null,
): number {
  const choices = selectableProviderOptionChoices(descriptor);
  const selected = choices.findIndex((option) => option.id === selectedValue);
  if (selected >= 0) return selected;
  return Math.max(
    0,
    choices.findIndex((option) => option.isDefault),
  );
}

export interface ProviderOptionSelectionLike {
  readonly id: string;
  readonly value: string | boolean;
}

export interface ModelSelectionLike {
  readonly instanceId: string;
  readonly model: string;
  readonly options?: ReadonlyArray<ProviderOptionSelectionLike> | null | undefined;
}

function canonicalModelSelectionOptions(
  options: ReadonlyArray<ProviderOptionSelectionLike> | null | undefined,
): Array<ProviderOptionSelectionLike> {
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

/** Order-insensitive structural comparison of two model selections (treating absent/null/empty options equally). */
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
    (entry, index) =>
      entry.id === rightOptions[index]?.id && entry.value === rightOptions[index]?.value,
  );
}

/**
 * A model with a fastMode switch counts as Fast off unless the selection says otherwise,
 * so the persisted selection matches what the picker displays.
 */
export function withImplicitFastModeDefault(
  descriptors: ReadonlyArray<ProviderOptionDescriptor>,
  options: ReadonlyArray<ProviderOptionSelectionLike> | null | undefined,
): ReadonlyArray<ProviderOptionSelectionLike> | undefined {
  if (options?.some((o) => o.id === "fastMode")) return options ?? undefined;
  if (!descriptors.some((d) => d.type === "boolean" && d.id === "fastMode")) {
    return options ?? undefined;
  }
  return [...(options ?? []), { id: "fastMode", value: false }];
}
