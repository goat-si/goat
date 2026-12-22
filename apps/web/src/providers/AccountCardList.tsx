// Settings > Providers: every account of one provider in one place, numbered in the order GOAT uses them (#1 is the
// default). Each card shows who is signed in and the room left, and holds that account's own actions.
import { useRef, useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { accountCredits, accountResetCredits, usesApiKey } from "./accounts.ts";
import { AccountPolicyRows, type AccountPolicy } from "./AccountPolicyRows.tsx";
import { Button, DotMark, Logo, Section } from "./ui.tsx";
import { UsageWindowBar } from "./UsageSection.tsx";
import { iconOf, maskEmail, providerState, titleParts } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";
import "./accounts.css";

export interface AccountCardActions {
  readonly onOpen: (instanceId: string) => void;
  /** Null while the order cannot be saved (not connected, or a host without the setting). */
  readonly onSetDefault: ((instanceId: string) => void) | null;
  readonly onMove: ((instanceId: string, step: -1 | 1) => void) | null;
  readonly onRename: (instanceId: string, name: string) => void;
  readonly onPause: (instanceId: string, paused: boolean) => void;
  readonly onSignOut: (instanceId: string) => void;
}

export function AccountCardList({ accounts, current, now, busy, actions, policy = null }: {
  readonly accounts: ReadonlyArray<ServerProviderEntry>;
  /** The account whose page this is. */
  readonly current: string;
  readonly now: number;
  readonly busy: boolean;
  readonly actions: AccountCardActions;
  /** The account settings the host states; null for a host without them. */
  readonly policy?: { readonly driver: string; readonly values: AccountPolicy; readonly onChange: (patch: AccountPolicy) => void } | null;
}) {
  const t = useWebT();
  const on = accounts.filter((a) => a.enabled).length;
  return (
    <Section title={t("providers.account.title")}>
      <ol data-account-cards="">
        {accounts.map((e, i) => (
          <AccountCard key={e.instanceId} e={e} position={i + 1} current={e.instanceId === current} now={now} busy={busy} actions={actions}
            canUp={e.enabled && i > 0} canDown={e.enabled && i < on - 1} />
        ))}
      </ol>
      {policy ? <AccountPolicyRows driver={policy.driver} policy={policy.values} onChange={policy.onChange} /> : null}
    </Section>
  );
}

function AccountCard({ e, position, current, now, busy, actions, canUp, canDown }: {
  readonly e: ServerProviderEntry;
  readonly position: number;
  readonly current: boolean;
  readonly now: number;
  readonly busy: boolean;
  readonly actions: AccountCardActions;
  readonly canUp: boolean;
  readonly canDown: boolean;
}) {
  const t = useWebT();
  const [renaming, setRenaming] = useState(false);
  // Closing the name field gives the focus back to the button that opened it.
  const refocus = useRef(false);
  const stopRenaming = () => { refocus.current = true; setRenaming(false); };
  const parts = titleParts(e);
  const account = parts.account ?? t("providers.detail.accountN", { count: position });
  const auth = e.probe.auth;
  const signedIn = auth.status === "authenticated";
  const who = signedIn ? [auth.email ? maskEmail(auth.email) : null, auth.label].filter(Boolean).join(" · ") : "";
  const state = providerState(e);
  const isDefault = position === 1 && e.enabled;
  const credits = accountCredits(e);
  const resets = accountResetCredits(e);
  const windows = e.usage && e.usage.status !== "unavailable" && Array.isArray(e.usage.windows) ? e.usage.windows : [];
  return (
    <li data-account-card={e.instanceId} data-current={current ? "" : undefined} data-paused={e.enabled ? undefined : ""}>
      <div data-account-head="">
        <Logo icon={iconOf(e)} size={20} accountIndex={position} />
        {renaming ? (
          <RenameForm name={parts.account ?? ""} label={t("providers.account.nameLabel")} save={t("providers.action.save")} busy={busy}
            onSave={(name) => { stopRenaming(); if (name !== parts.account) actions.onRename(e.instanceId, name); }} onCancel={stopRenaming} />
        ) : (
          <>
            <span data-account-number="" aria-hidden="true">#{position}</span>
            <button type="button" data-account-name="" aria-current={current ? "page" : undefined} onClick={() => actions.onOpen(e.instanceId)}>{account}</button>
            <HintTooltip label={t("providers.account.rename", { account })}>
              <button type="button" data-account-icon="" aria-label={t("providers.account.rename", { account })} disabled={busy} onClick={() => setRenaming(true)}
                ref={(node) => { if (node && refocus.current) { refocus.current = false; node.focus(); } }}>
                <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 20h4L19 9l-4-4L4 16v4ZM13 7l4 4" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" /></svg>
              </button>
            </HintTooltip>
          </>
        )}
        <span data-account-spacer="" />
        {isDefault ? <span data-account-default="">{t("providers.account.default")}</span>
          : e.enabled && actions.onSetDefault && !usesApiKey(e) ? (
            <button type="button" data-account-set-default="" disabled={busy} aria-label={t("providers.account.setDefaultAria", { account, provider: parts.name })}
              onClick={() => actions.onSetDefault?.(e.instanceId)}>{t("providers.account.setDefault")}</button>
          ) : null}
        {actions.onMove ? ([-1, 1] as const).map((step) => {
          const label = t(step < 0 ? "providers.account.moveUp" : "providers.account.moveDown", { account });
          return (
            <HintTooltip key={step} label={label}>
              <button type="button" data-account-icon="" data-account-move={step < 0 ? "up" : "down"} aria-label={label}
                disabled={busy || !(step < 0 ? canUp : canDown)} onClick={() => actions.onMove?.(e.instanceId, step)}>
                <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true"><path d={step < 0 ? "m6 15 6-6 6 6" : "m6 9 6 6 6-6"} fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" /></svg>
              </button>
            </HintTooltip>
          );
        }) : null}
      </div>
      <div data-account-state=""><DotMark dot={state.dot} /><span>{e.enabled ? who || state.word : t("providers.account.paused")}</span></div>
      {e.enabled && windows.length > 0 ? (
        <div data-account-windows="">
          {windows.map((w) => <UsageWindowBar key={w.id} window={w} now={now} stale={e.usage?.status === "stale"} named />)}
        </div>
      ) : null}
      {credits ? <div data-account-credit="extra">{t("providers.account.extraCredits", { amount: credits.unlimited ? t("providers.account.creditsUnlimited") : credits.balance ?? t("providers.account.creditsAvailable") })}</div> : null}
      {resets > 0 ? <div data-account-credit="reset">{t("providers.account.resetCredits", { count: resets })}</div> : null}
      <div data-account-actions="">
        <Button disabled={busy} onClick={() => actions.onPause(e.instanceId, e.enabled)} label={t(e.enabled ? "providers.account.pauseAria" : "providers.account.resumeAria", { account })}>
          {t(e.enabled ? "providers.account.pause" : "providers.account.resume")}
        </Button>
        {signedIn && auth.canLogout ? <Button disabled={busy} onClick={() => actions.onSignOut(e.instanceId)}>{t("providers.account.signOutOnly", { account })}</Button> : null}
      </div>
    </li>
  );
}

function RenameForm({ name, label, save, busy, onSave, onCancel }: {
  readonly name: string; readonly label: string; readonly save: string; readonly busy: boolean;
  readonly onSave: (name: string) => void; readonly onCancel: () => void;
}) {
  const [draft, setDraft] = useState(name);
  const focused = useRef(false);
  const imeForm = useImeSafeFormProps({
    onKeyDown: (event) => {
      if (event.key !== "Escape" || isImeComposingEvent(event)) return;
      event.preventDefault();
      event.stopPropagation();
      onCancel();
    },
  });
  const trimmed = draft.trim();
  return (
    <form {...imeForm} data-account-rename="" onSubmit={(event) => { event.preventDefault(); if (trimmed && !busy) onSave(trimmed); }}>
      <input aria-label={label} value={draft} maxLength={60} autoComplete="off" onChange={(event) => setDraft(event.currentTarget.value)}
        ref={(node) => { if (node && !focused.current) { focused.current = true; node.focus(); node.select(); } }} />
      <button type="submit" disabled={!trimmed || busy}>{save}</button>
    </form>
  );
}
