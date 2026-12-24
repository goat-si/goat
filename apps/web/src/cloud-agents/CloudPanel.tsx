// The panel of the Cloud dropdown: the account, what the check says, and what the provider lets a person choose.
import type { ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { ProviderGlyph } from "@goat2/provider-icons";
import { CheckIcon, EnvironmentMachineIcon, PlusIcon } from "./icons.ts";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { canOpenProviders, openProviders } from "../providers/navigation.ts";
import { CloudGateNote } from "./CloudGateNote.tsx";
import { CloudSpawnControls } from "./CloudSpawnControls.tsx";
import type { CloudCheck, CloudCheckout } from "./cloudCheck.ts";
import { pickCloudTarget, useCloudDraft } from "./cloudDraftStore.ts";
import { shortTime } from "./cloudFormat.ts";
import type { MachineAccounts } from "./cloudOverviews.ts";
import { accountRows, canPickAccount, capabilitiesOf, connectRows, sameCloudTarget, type CloudAccountRow } from "./cloudTargets.ts";
import "../i18n/groups/cloudAgents.ts";

const ROW = "flex w-full min-w-0 items-start gap-2 rounded-lg px-2 py-1.5 text-left outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";
const PRESS = " cursor-pointer hover:bg-accent";

function RowText({ title, detail }: { readonly title: string; readonly detail: string }) {
  return (
    <span className="flex min-w-0 flex-1 flex-col">
      <span className="truncate font-semibold text-[13px] text-foreground leading-[18px]">{title}</span>
      <span className="text-muted-foreground text-xs leading-4">{detail}</span>
    </span>
  );
}

function AccountRow({ row, chosen }: { readonly row: CloudAccountRow; readonly chosen: boolean }) {
  const t = useWebT();
  const mark = <span className="mt-0.5 inline-flex size-4 shrink-0 items-center justify-center"><ProviderGlyph driver={row.driver} size={16} /></span>;
  const until = row.until ? t("cloudAgents.account.limitedUntil", { time: shortTime(row.until) }) : t("cloudAgents.account.limited");
  const detail = {
    ready: t("cloudAgents.account.ready"), limited: until, closed: row.why ?? t("cloudAgents.account.closed"), credential_missing: t(row.target.providerId === "grokCloud" ? "cloudAgents.account.noGrokSignIn" : "cloudAgents.account.noKey"),
  }[row.standing];
  const title = row.provider + " · " + row.account;
  const manage = () => openProviders({ instanceId: row.target.providerInstanceId, scopeMachine: row.target.machine?.nodeId ?? null });
  if (!canPickAccount(row.standing)) {
    return (
      <div className={ROW} data-cloud-account={row.target.providerInstanceId} data-standing={row.standing}>
        {mark}
        <RowText title={title} detail={detail} />
        {canOpenProviders() ? (
          <button type="button" data-cloud-account-manage="" onClick={manage}
            className="shrink-0 cursor-pointer rounded-xs text-foreground text-xs underline underline-offset-2 outline-none focus-visible:ring-2 focus-visible:ring-ring">
            {t(row.standing === "credential_missing" && row.target.providerId !== "grokCloud" ? "cloudAgents.account.addKey" : "cloudAgents.account.manage")}
          </button>
        ) : null}
      </div>
    );
  }
  return (
    <button type="button" aria-pressed={chosen} className={ROW + PRESS} data-cloud-account={row.target.providerInstanceId} data-standing={row.standing}
      onClick={() => { if (!chosen) pickCloudTarget(row.target); }}>
      {mark}
      <RowText title={title} detail={detail} />
      {chosen ? <CheckIcon aria-hidden="true" className="mt-0.5 size-3.5 shrink-0" /> : null}
    </button>
  );
}

function MachineGroup({ entry, named, children }: { readonly entry: MachineAccounts; readonly named: boolean; readonly children: ReactNode }) {
  const t = useWebT();
  if (entry.status === "failed") {
    return <p role="status" className="px-2 py-1.5 text-muted-foreground text-xs" data-cloud-machine-failed="">
      {t("cloudAgents.panel.machineFailed", { machine: entry.machine?.name ?? t("cloudAgents.panel.thisMachine"), reason: entry.message ?? "" })}
    </p>;
  }
  return <>
    {named ? <div className="px-2 pt-2 pb-1 font-medium text-muted-foreground text-xs">{entry.machine?.name ?? t("cloudAgents.panel.thisMachine")}</div> : null}
    {children}
  </>;
}

const nodeOf = (machine: MachineRef | null) => machine?.nodeId ?? "this";

export function CloudPanel({ client, checkout, accounts, check, checking }: {
  readonly client: HostClient;
  readonly checkout: CloudCheckout | null;
  readonly accounts: ReadonlyArray<MachineAccounts>;
  readonly check: CloudCheck | null;
  readonly checking: boolean;
}) {
  const t = useWebT();
  const { target, choices } = useCloudDraft();
  const shown = accounts.filter((entry) => entry.machine === null || entry.status === "failed" || accountRows(entry).length > 0);
  const named = shown.length > 1;
  return (
    <div className="flex max-h-[min(34rem,var(--available-height))] flex-col overflow-y-auto p-1" data-cloud-panel-body="">
      <div role="group" aria-label={t("cloudAgents.panel.accounts")}>
        <button type="button" aria-pressed={target === null} className={ROW + PRESS} data-cloud-off="" onClick={() => pickCloudTarget(null)}>
          <EnvironmentMachineIcon kind="laptop" className="mt-0.5 size-4 shrink-0" />
          <RowText title={t("cloudAgents.panel.machine")} detail={t("cloudAgents.panel.machineHelp")} />
          {target === null ? <CheckIcon aria-hidden="true" className="mt-0.5 size-3.5 shrink-0" /> : null}
        </button>
        {shown.map((entry) => (
          <MachineGroup key={nodeOf(entry.machine)} entry={entry} named={named}>
            {accountRows(entry).map((row) => <AccountRow key={row.key} row={row} chosen={sameCloudTarget(row.target, target)} />)}
            {entry.machine === null && canOpenProviders() ? connectRows(entry).map((row) => (
              <button key={row.key} type="button" className={ROW + PRESS} data-cloud-connect={row.providerId}
                onClick={() => openProviders({ view: "add", scopeMachine: null })}>
                <span className="mt-0.5 inline-flex size-4 shrink-0 items-center justify-center"><ProviderGlyph driver={row.driver} size={16} /></span>
                <RowText title={t("cloudAgents.connect.title", { provider: row.provider })} detail={t("cloudAgents.connect.help")} />
                <PlusIcon aria-hidden="true" className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
              </button>
            )) : null}
          </MachineGroup>
        ))}
      </div>
      {target ? (
        <div className="flex flex-col gap-3 px-2 pt-3 pb-2">
          <CloudGateNote client={client} target={target} checkout={checkout} accounts={accounts} check={check} checking={checking} />
          <CloudSpawnControls target={target} choices={choices} capabilities={capabilitiesOf(accounts, target)} />
        </div>
      ) : null}
    </div>
  );
}
