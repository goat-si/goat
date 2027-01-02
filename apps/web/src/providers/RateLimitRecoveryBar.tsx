import "../i18n/groups/providers.ts";
import { useState, type MouseEvent } from "react";
import { useWebT } from "../i18n/index.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useMinuteNow } from "../mux/minuteNow.ts";
import type { MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { accountsOf } from "./accounts.ts";
import { nextOpenAccount, paidAccount } from "./accountChanges.ts";
import { useAccountView } from "./providerOrder.ts";
import type { Selection } from "./defaultSelection.ts";
import { titleParts } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";
import { ThreadAutoResumeToggle } from "../usage/ThreadAutoResumeToggle.tsx";
import "./accounts.css";

export interface PaidRecovery { readonly kind: "reset-credit" | "paid-api"; readonly onUse: () => void }

export function RateLimitRecoveryBar({ label, detail, nextAccount, all = null, onOtherProvider, paid = null, onWait, autoResume = null }: {
  readonly label: string;
  readonly detail: string;
  /** Null: the provider has one account. "none": it has several and none can take over. */
  readonly nextAccount: { readonly name: string; readonly onUse: () => void } | "none" | null;
  /** Other threads stopped at a limit of this account: moves them all, this one too. */
  readonly all?: { readonly name: string; readonly count: number; readonly onUse: () => void } | null;
  readonly onOtherProvider: ((event: MouseEvent<HTMLButtonElement>) => void) | null;
  /** Only when the host can really spend it. */
  readonly paid?: PaidRecovery | null;
  readonly onWait: () => void;
  /** Optional per-thread opt-in auto-resume toggle (Spec L1-P2-03). */
  readonly autoResume?: { readonly threadId: string; readonly resetAt: string | null; readonly now: number } | null;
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
        {all ? <button type="button" data-limit-choice="all" onClick={all.onUse}>{t("providers.limit.moveAll", { account: all.name, count: all.count })}</button> : null}
        {onOtherProvider ? <button type="button" data-limit-choice="provider" data-status-banner-action="switch-model" onClick={onOtherProvider}>{t("providers.limit.otherProvider")}</button> : null}
        {paid ? <button type="button" data-limit-choice={paid.kind} onClick={paid.onUse}>{t(paid.kind === "reset-credit" ? "providers.limit.resetCredit" : "providers.limit.paidApi")}</button> : null}
        <button type="button" data-limit-choice="wait" onClick={onWait}>{t("providers.limit.wait")}</button>
      </div>
      {autoResume ? (
        <ThreadAutoResumeToggle
          threadId={autoResume.threadId}
          resetAt={autoResume.resetAt}
          now={autoResume.now}
        />
      ) : null}
    </div>
  );
}

/** The threads a usage limit of this account stopped. The host takes at most 256 at a time. */
const stoppedOn = (cards: Readonly<Record<string, ThreadCard>> | undefined, account: string): string[] =>
  Object.values(cards ?? {})
    .filter((c) => c.needsYou?.kind === "usage_limit" && !c.activeRunId && !c.archivedAt && !c.settledAt && !c.machine && c.engine.providerInstanceId === account)
    .map((c) => c.id).slice(0, 256);

/** The bar for one thread: finds the next account with room and moves only this thread to it. */
export function ThreadRateLimitRecovery({ label, detail, selection, entries, threadId = null, machine, running, onChange, onDefer, onOtherProvider }: {
  readonly label: string;
  readonly detail: string;
  readonly selection: Selection | null;
  readonly entries: ReadonlyArray<ServerProviderEntry> | null;
  /** This thread, when the host can move it with its stopped work; without it the pick only changes its model. */
  readonly threadId?: string | null;
  /** The other machine the thread runs on, whose accounts these are; null for this one. */
  readonly machine: MachineRef | null;
  /** A turn is running: the switch waits for the next one, as a pick in the model picker does. */
  readonly running: boolean;
  readonly onChange: ((selection: Selection) => void) | null;
  readonly onDefer: (selection: Selection) => void;
  readonly onOtherProvider: (event: MouseEvent<HTMLButtonElement>) => void;
}) {
  const t = useWebT();
  const { view, edit } = useAccountView({ elsewhere: machine !== null, machine });
  const client = useOptionalHostClient();
  const [refused, setRefused] = useState<string | null>(null);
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
  const nextName = next ? titleParts(next).account ?? t("providers.detail.accountN", { count: accounts.indexOf(next) + 1 }) : "";
  // This machine's threads only: the list says little about what another machine's threads wait for.
  const stopped = client && edit && selection && machine === null ? stoppedOn(client.getSnapshot().state?.cards, selection.instanceId) : [];
  const move = async (to: ServerProviderEntry, threadIds: string[]) => {
    if (!edit) return;
    setWaitingFor(key);
    const why = await edit(to.driver, [{ kind: "move_threads", instanceId: to.instanceId, threadIds }]);
    if (why === null) return;
    setRefused(why);
    setWaitingFor(null);
  };
  // The host sends the stopped messages again there. A plain model change would leave the thread idle.
  const goOnWith = (to: ServerProviderEntry) => { if (edit && threadId !== null && stopped.includes(threadId)) void move(to, [threadId]); else moveTo(to.instanceId); };
  const resetAt = current?.accountHealth?.cooldownUntil ?? current?.usage?.windows.find((w) => w.exhausted === true || w.usedPercent >= 100)?.resetsAt ?? null;
  return (
    <RateLimitRecoveryBar
      label={label}
      detail={refused ?? detail}
      all={next && stopped.length > 1 ? { name: nextName, count: stopped.length, onUse: () => void move(next, stopped) } : null}
      nextAccount={accounts.length < 2 || !onChange ? null : next && selection
        ? {
            name: nextName,
            onUse: () => goOnWith(next),
          }
        : "none"}
      paid={paid ? { kind: "paid-api", onUse: () => goOnWith(paid) } : null}
      onOtherProvider={onChange ? onOtherProvider : null}
      onWait={() => setWaitingFor(key)}
      autoResume={threadId !== null && machine === null ? { threadId, resetAt, now } : null}
    />
  );
}
