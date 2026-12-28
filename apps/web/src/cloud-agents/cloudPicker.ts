// The cloud accounts of one machine as entries of the app's own model picker, so a cloud start is chosen as any other. Its first model
// is the provider's own choice, which is what a start without a model gets. Every other one, and its efforts, is what the host says the
// account may use.
import type { CloudAgentCapabilities, CloudAgentModel, ProviderCapabilities } from "@goat2/contracts-rs";
import type { Selection } from "../providers/defaultSelection.ts";
import { PROVIDERS_CHOICE } from "../providers/effortModel.ts";
import type { ServerProviderEntry, ServerProviderModel } from "../providers/wire.ts";
import type { MachineAccounts } from "./cloudOverviews.ts";
import type { CloudChoices } from "./cloudSpawn.ts";
import { accountRows, canPickAccount, capabilitiesOf, sameCloudTarget, type CloudTarget } from "./cloudTargets.ts";

const EFFORT = "reasoningEffort";
/** A cloud account can be the account of a local program too, with other models. Its own id keeps their favorites apart. */
const PREFIX = "cloud:";
const entryId = (target: CloudTarget): string => PREFIX + target.providerId + ":" + target.providerInstanceId;

export interface PickerWords {
  /** "Devin's default model" */
  readonly defaultModel: (provider: string) => string;
  readonly defaultEffort: string;
  /** "Devin Cloud", the head of the provider's list. */
  readonly cloud: (provider: string) => string;
  readonly effort: string;
}

function pickerModel(model: CloudAgentModel, words: PickerWords): ServerProviderModel {
  return {
    slug: model.id, name: model.label ?? model.id, isCustom: false,
    capabilities: model.efforts.length === 0 ? null : { optionDescriptors: [{
      type: "select", id: EFFORT, label: words.effort,
      options: [{ id: PROVIDERS_CHOICE, label: words.defaultEffort, isDefault: true }, ...model.efforts.map((effort) => ({ id: effort, label: effort }))],
    }] },
  };
}

function modelsOf(provider: string, can: CloudAgentCapabilities | null, words: PickerWords): ServerProviderModel[] {
  return [{ slug: PROVIDERS_CHOICE, name: words.defaultModel(provider), isCustom: false, isDefault: true, capabilities: null }, ...(can?.models ?? []).map((model) => pickerModel(model, words))];
}

/** null while the machine has not answered yet: the picker says that it loads. */
export function pickerEntries(accounts: ReadonlyArray<MachineAccounts>, target: CloudTarget, words: PickerWords): ServerProviderEntry[] | null {
  const holder = accounts.find((entry) => (entry.machine?.nodeId ?? null) === (target.machine?.nodeId ?? null));
  if (!holder || (holder.status === "loading" && holder.providers.length === 0)) return null;
  return accountRows(holder).filter((row) => canPickAccount(row.standing) || sameCloudTarget(row.target, target)).map((row) => {
    const health = holder.providers.find((provider) => provider.providerId === row.target.providerId)?.accounts.find((account) => account.providerInstanceId === row.target.providerInstanceId)?.health;
    return {
      instanceId: entryId(row.target), driver: row.driver, cloudName: words.cloud(row.provider), displayName: row.account, enabled: true,
      // A cloud account runs none of a local program's sessions, so none of these is claimed.
      capabilities: {} as ProviderCapabilities,
      ...(health ? { accountHealth: health } : {}),
      probe: { installed: true, version: null, status: "ready", auth: { status: "authenticated" }, models: modelsOf(row.provider, capabilitiesOf(accounts, row.target), words), checkedAt: "" },
    };
  });
}

/** What the picker shows as chosen. */
export function pickerSelection(target: CloudTarget, choices: CloudChoices): Selection {
  return {
    instanceId: entryId(target), model: choices.model ?? PROVIDERS_CHOICE,
    ...(choices.model && choices.effort ? { options: [{ id: EFFORT, value: choices.effort }] } : {}),
  };
}

/** The account of a pick, or null when it is gone. */
export const pickedAccount = (accounts: ReadonlyArray<MachineAccounts>, target: CloudTarget, next: Selection): CloudTarget | null =>
  accounts.flatMap(accountRows).find((row) => entryId(row.target) === next.instanceId && (row.target.machine?.nodeId ?? null) === (target.machine?.nodeId ?? null))?.target ?? null;

/** What a pick means for the draft. Another model keeps an effort that it has too. */
export function pickedChoice(entries: ReadonlyArray<ServerProviderEntry>, before: CloudChoices, from: Selection, next: Selection): Pick<CloudChoices, "model" | "effort"> {
  const model = entries.find((entry) => entry.instanceId === next.instanceId)?.probe.models.find((entry) => entry.slug === next.model);
  if (!model || model.isDefault) return { model: null, effort: null };
  const steps = model.capabilities?.optionDescriptors?.flatMap((option) => (option.type === "select" && option.id === EFFORT ? option.options.map((step) => step.id) : [])) ?? [];
  const said = next.options?.find((option) => option.id === EFFORT)?.value;
  const effort = said ?? (next.instanceId === from.instanceId ? before.effort : null);
  return { model: model.slug, effort: typeof effort === "string" && effort !== PROVIDERS_CHOICE && steps.includes(effort) ? effort : null };
}
