// The composer's model control while the draft runs in a cloud: the same control as for a machine, over the cloud accounts.
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { ModelChip } from "../providers/ModelChip.tsx";
import type { Selection } from "../providers/defaultSelection.ts";
import { changeCloudChoices, pickCloudTarget, useCloudDraft } from "./cloudDraftStore.ts";
import { useCloudAccounts } from "./cloudOverviews.ts";
import { pickedAccount, pickedChoice, pickerEntries, pickerSelection, type PickerWords } from "./cloudPicker.ts";
import { currentChoices } from "./cloudSpawn.ts";
import { capabilitiesOf } from "./cloudTargets.ts";
import "../i18n/groups/cloudAgents.ts";

export function CloudModelChip({ client, label, openRequestNonce }: { readonly client: HostClient; readonly label: string; readonly openRequestNonce: number }) {
  const t = useWebT();
  const { target, choices } = useCloudDraft();
  const accounts = useCloudAccounts(client);
  if (!target) return null;
  const words: PickerWords = { defaultModel: (provider) => t("cloudAgents.option.defaultModel", { provider }), defaultEffort: t("cloudAgents.option.default"), effort: t("cloudAgents.option.effort"), cloud: (provider) => provider + " " + t("cloudAgents.sidebar.title") };
  const entries = pickerEntries(accounts, target, words);
  const chosen = currentChoices(choices, capabilitiesOf(accounts, target));
  const selection = pickerSelection(target, chosen);
  const pick = (next: Selection) => {
    const picked = pickedChoice(entries ?? [], chosen, selection, next);
    if (next.instanceId !== selection.instanceId) {
      const account = pickedAccount(accounts, target, next);
      if (!account) return;
      pickCloudTarget(account);
    }
    changeCloudChoices(picked);
  };
  return (
    <div data-cloud-model="" className="flex min-w-0 shrink items-center">
      <ModelChip label={label} selection={selection} onChange={pick} machine={target.machine} entriesOverride={entries} openRequestNonce={openRequestNonce} />
    </div>
  );
}
