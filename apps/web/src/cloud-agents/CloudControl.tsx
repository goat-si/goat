// The second row's Cloud dropdown. It shows where the draft runs and opens the panel. It asks this machine for its accounts once, and a
// provider only after a person picked an account.
import { useEffect } from "react";
import { ProviderGlyph } from "@goat2/provider-icons";
import { ComposerControl, ComposerControlChevron } from "../components/chat/ComposerControl.tsx";
import { CloudIcon } from "../components/solar";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover.tsx";
import { useExecutionFleet } from "../executionMachine.tsx";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { useNewThreadDraft } from "../newThreadDraft.ts";
import { CloudPanel } from "./CloudPanel.tsx";
import { checkKey, runCloudCheck, startDecision, useCloudCheck } from "./cloudCheck.ts";
import { changeCloudDraft, useCloudDraft } from "./cloudDraftStore.ts";
import { loadCloudAccounts, useCloudAccounts } from "./cloudOverviews.ts";
import { findAccount, offersCloud } from "./cloudTargets.ts";
import { draftCheckout } from "./draftCheckout.ts";
import "../i18n/groups/cloudAgents.ts";

/** Other machines whose accounts the panel lists. */
const MAX_MACHINES = 8;

export function CloudControl({ client }: { readonly client: HostClient }) {
  const t = useWebT();
  const draft = useNewThreadDraft();
  const cloud = useCloudDraft();
  const accounts = useCloudAccounts(client);
  const check = useCloudCheck(client);
  const { machines, localNodeId } = useExecutionFleet();
  const { target } = cloud;
  const checkout = draftCheckout(draft);
  const key = target && checkout && !cloud.withoutRepository ? checkKey(target, checkout) : null;

  // ratchet-allow react-effect-hooks -- reads this machine's accounts once per host; the answer lives in an external store.
  useEffect(() => { void loadCloudAccounts(client, null); }, [client]);
  // ratchet-allow react-effect-hooks -- asks about the repository when the picked account, folder or branch changes, wherever it was changed.
  useEffect(() => {
    if (key !== null && target && checkout) void runCloudCheck(client, target, checkout);
  }, [client, key]);

  if (!accounts.some(offersCloud)) return null;
  const account = target ? findAccount(accounts, target) : null;
  const checking = key !== null && (check?.key !== key || check.phase === "checking");
  const stopped = target !== null && !checking && startDecision(checkout, check, cloud).kind === "panel";
  const open = (next: boolean) => {
    changeCloudDraft({ panelOpen: next });
    if (!next) return;
    void loadCloudAccounts(client, null);
    for (const machine of machines.filter((entry) => entry.available && entry.nodeId !== localNodeId).slice(0, MAX_MACHINES)) {
      void loadCloudAccounts(client, { nodeId: machine.nodeId, name: machine.name });
    }
  };
  return (
    <Popover open={cloud.panelOpen} onOpenChange={open}>
      <PopoverTrigger
        render={<ComposerControl size="xs" />}
        className={target ? "min-w-0 max-w-full text-foreground" : "min-w-0 max-w-full"}
        aria-label={t(stopped ? "cloudAgents.control.labelStopped" : "cloudAgents.control.label")}
        data-cloud-control={target ? "on" : "off"}
        data-composer-context-control
      >
        {account ? <ProviderGlyph driver={account.driver} size={12} /> : <CloudIcon aria-hidden="true" className="size-3 shrink-0" />}
        <span className="min-w-0 truncate" data-composer-control-label="">
          {account ? account.provider + " · " + account.account : t("cloudAgents.control.title")}
        </span>
        {stopped ? <span aria-hidden="true" data-cloud-control-stopped="" className="size-1.5 shrink-0 rounded-full bg-(--signal-needs)" /> : null}
        <ComposerControlChevron size="xs" />
      </PopoverTrigger>
      <PopoverPopup side="top" align="start" width="lg" padding="none" contentGrows data-cloud-panel="">
        <CloudPanel client={client} checkout={checkout} accounts={accounts} check={check?.key === key ? check : null} checking={checking} />
      </PopoverPopup>
    </Popover>
  );
}
