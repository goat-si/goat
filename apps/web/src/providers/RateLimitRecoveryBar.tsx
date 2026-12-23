// A thread that ran into its account's limit: what happened and every way on that really exists now. Another provider,
// the next account with room, a paid way when the host offers one, or waiting for the reset.
import "../i18n/groups/providers.ts";
import { useState, type MouseEvent } from "react";
import { useWebT } from "../i18n/index.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useMinuteNow } from "../mux/minuteNow.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { accountsOf } from "./accounts.ts";
import { nextOpenAccount, paidAccount } from "./accountChanges.ts";
import { useAccountView } from "./providerOrder.ts";
import type { Selection } from "./defaultSelection.ts";
import { titleParts } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";
import "./accounts.css";

export interface PaidRecovery { readonly kind: "reset-credit" | "paid-api"; readonly onUse: () => void }

export function RateLimitRecoveryBar({ label, detail, nextAccount, onOtherProvider, paid = null, onWait }: {
  readonly label: string;
  readonly detail: string;
  /** Null: the provider has one account. "none": it has several and none can take over. */
  readonly nextAccount: { readonly name: string; readonly onUse: () => void } | "none" | null;
  readonly onOtherProvider: ((event: MouseEvent<HTMLButtonElement>) => void) | null;
  /** Only when the host can really spend it. */
  readonly paid?: PaidRecovery | null;
  readonly onWait: () => void;
}) {
  const t = useWebT();
  return (
    <div role="status" data-rate-limit-recovery="" data-status-banner="rate-limit">
      <p><strong>{label}</strong> <span>{detail}</span></p>
      <div data-rate-limit-choices="">
        {nextAccount === "none" ? (
          <HintTooltip label={t("providers.limit.noAccountHint")} describe>
            <button type="button" data-limit-choice="account" aria-disabled="true">{t("providers.limit.noAccount")}</button>
          </HintTooltip>
        ) : nextAccount ? (
          <button type="button" data-limit-choice="account" onClick={nextAccount.onUse}>{t("providers.limit.useAccount", { account: nextAccount.name })}</button>
        ) : null}
        {onOtherProvider ? <button type="button" data-limit-choice="provider" data-status-banner-action="switch-model" onClick={onOtherProvider}>{t("providers.limit.otherProvider")}</button> : null}
        {paid ? <button type="button" data-limit-choice={paid.kind} onClick={paid.onUse}>{t(paid.kind === "reset-credit" ? "providers.limit.resetCredit" : "providers.limit.paidApi")}</button> : null}
        <button type="button" data-limit-choice="wait" onClick={onWait}>{t("providers.limit.wait")}</button>
      </div>
    </div>
  );
}

/** The bar for one thread: finds the next account with room and moves only this thread to it. */
export function ThreadRateLimitRecovery({ label, detail, selection, entries, machine, running, onChange, onDefer, onOtherProvider }: {
  readonly label: string;
  readonly detail: string;
  readonly selection: Selection | null;
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
  /** The other machine the thread runs on, whose accounts these are; null for this one. */
  readonly machine: MachineRef | null;
  /** A turn is running: the switch waits for the next one, as a pick in the model picker does. */
  readonly running: boolean;
  readonly onChange: ((selection: Selection) => void) | null;
  readonly onDefer: (selection: Selection) => void;
  readonly onOtherProvider: (event: MouseEvent<HTMLButtonElement>) => void;
}) {
  const t = useWebT();
  const { view } = useAccountView({ elsewhere: machine !== null, machine });
  const now = useMinuteNow();
  const [waitingFor, setWaitingFor] = useState<string | null>(null);
  // The message names the limit that was hit, so it is done with once the person moved on, on whichever account.
  const key = [label, detail].join("/");
  if (waitingFor === key) return null;
  const current = entries?.find((e) => e.instanceId === selection?.instanceId);
  const accounts = entries && current ? accountsOf(entries, current, view) : [];
  const next = selection && onChange ? nextOpenAccount(accounts, selection.instanceId, selection.model, now, view) : null;
  // An API key account bills per use, so it is its own choice and never the "next account".
  const paid = selection && onChange ? paidAccount(accounts, selection.instanceId, selection.model, now, view) : null;
  const moveTo = (instanceId: string) => { if (!selection || !onChange) return; setWaitingFor(key); (running ? onDefer : onChange)({ ...selection, instanceId }); };
  return (
    <RateLimitRecoveryBar
      label={label}
      detail={detail}
      nextAccount={accounts.length < 2 || !onChange ? null : next && selection
        ? {
            name: titleParts(next).account ?? t("providers.detail.accountN", { count: accounts.indexOf(next) + 1 }),
            onUse: () => moveTo(next.instanceId),
          }
        : "none"}
      paid={paid ? { kind: "paid-api", onUse: () => moveTo(paid.instanceId) } : null}
      onOtherProvider={onChange ? onOtherProvider : null}
      onWait={() => setWaitingFor(key)}
    />
  );
}
