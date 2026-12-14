import type { MachineRef, PersistenceControlAction } from "@goat2/contracts-rs";

const MODE = "persistenceMode";
const EFFORT = "reasoningEffort";

type Option = { readonly id: string; readonly value: string | boolean };
type Selection = { readonly options?: readonly Option[] | null | undefined };
type Descriptors = readonly {
  readonly type: string;
  readonly id: string;
  readonly currentValue?: string | boolean | undefined;
  readonly options?: readonly { readonly id: string; readonly isDefault?: boolean | undefined }[] | undefined;
}[] | null | undefined;

function legacy(option: Option): boolean {
  return option.id === EFFORT && option.value === "persistent";
}

export function persistenceEnabled(selection: Selection | null | undefined): boolean {
  const options = selection?.options;
  const mode = options?.find((option) => option.id === MODE);
  return mode ? mode.value === true : options?.some(legacy) === true;
}

export function supportsPersistence(descriptors: Descriptors): boolean {
  return descriptors?.some((item) => item.id === MODE && item.type === "boolean") === true;
}

/** New chats and child selections inherit the ordinary effort only. */
export function withoutPersistence<S extends Selection>(selection: S): S {
  const options = selection.options;
  if (!options?.some((option) => option.id === MODE || legacy(option))) return selection;
  return { ...selection, options: options.filter((option) => option.id !== MODE && !legacy(option)) };
}

/** Preserve the ordinary effort even when it was previously implicit in the catalog. */
export function withPersistence<S extends Selection>(selection: S, descriptors: Descriptors, enabled: boolean): S {
  if (enabled && !supportsPersistence(descriptors)) return selection;
  const options = [...(withoutPersistence(selection).options ?? [])];
  if (!options.some((option) => option.id === EFFORT)) {
    const effort = descriptors?.find((item) => item.id === EFFORT && item.type === "select");
    const choices = effort?.options?.filter((option) => option.id !== "persistent");
    const ordinary = choices?.find((option) => option.id === effort?.currentValue)
      ?? choices?.find((option) => option.isDefault)
      ?? choices?.[0];
    if (ordinary) options.push({ id: EFFORT, value: ordinary.id });
  }
  options.push({ id: MODE, value: enabled });
  return { ...selection, options };
}

export function buildPersistenceControlCommand(input: {
  readonly threadId: string;
  readonly action: PersistenceControlAction;
  readonly expectedRunId: string;
  readonly machine?: MachineRef | null | undefined;
}) {
  return {
    type: "persistence_control" as const,
    threadId: input.threadId,
    action: input.action,
    expectedRunId: input.expectedRunId,
    ...(input.machine ? { machine: input.machine } : {}),
  };
}
