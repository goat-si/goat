// Settings > Providers: every account of one provider in one place, numbered in the order GOAT tries them (#1 is the
// default). Each card shows who is signed in and the room left, and holds that account's own actions.
import "../i18n/groups/providers.ts";
import { useRef, useState } from "react";
import { flushSync } from "react-dom";
import { useWebT } from "../i18n/index.ts";
import { shownQuotaWindows } from "@goat2/client/antigravity-quota";
import { HintTooltip } from "../HintTooltip.tsx";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { accountCredits, accountResetCredits } from "./accountChanges.ts";
import { isPaused, usesApiKey, type AccountView } from "./accounts.ts";
import { AccountHealthNote, accountStatus } from "./accountHealth.tsx";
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
  readonly canMove: (instanceId: string, step: -1 | 1) => boolean;
  readonly onRename: (instanceId: string, name: string) => void;
  readonly onPause: (instanceId: string, paused: boolean) => void;
  readonly onSignOut: (instanceId: string) => void;
  /** Asks first. Only an added account has it: the host never deletes the built-in one. */
  readonly onDelete: (instanceId: string) => void;
}

export function AccountCardList({ accounts, view, current, now, busy, actions }: {
  readonly accounts: ReadonlyArray<ServerProviderEntry>;
  readonly view: AccountView;
  /** The account whose page this is. */
  readonly current: string;
  readonly now: number;
  readonly busy: boolean;
  readonly actions: AccountCardActions;
}) {
  const t = useWebT();
  const list = useRef<HTMLOListElement>(null);
  // These clicks move the card or take their own button away, which would drop the keyboard focus to the page.
  const keepFocus = (instanceId: string, run: () => void, button?: string) => {
    flushSync(run);
    const card = list.current?.querySelector('[data-account-card="' + CSS.escape(instanceId) + '"]');
    const target = (button ? card?.querySelector<HTMLElement>(button + ":not(:disabled)") : null)
      ?? card?.querySelector<HTMLElement>("[data-account-move]:not(:disabled)") ?? card?.querySelector<HTMLElement>("[data-account-name]");
    target?.focus();
  };
  const { onSetDefault, onMove } = actions;
  const cardActions: AccountCardActions = {
    ...actions,
    onSetDefault: onSetDefault && ((id) => keepFocus(id, () => onSetDefault(id))),
    onMove: onMove && ((id, step) => keepFocus(id, () => onMove(id, step), step < 0 ? '[data-account-move="up"]' : '[data-account-move="down"]')),
  };
  return (
    <Section title={t("providers.account.title")}>
      <ol ref={list} data-account-cards="">
        {accounts.map((e, i) => (
          <AccountCard key={e.instanceId} e={e} accounts={accounts} view={view} position={i + 1} current={e.instanceId === current} now={now} busy={busy} actions={cardActions} />
        ))}
      </ol>
    </Section>
  );
}

function AccountCard({ e, accounts, view, position, current, now, busy, actions }: {
  readonly e: ServerProviderEntry;
  readonly accounts: ReadonlyArray<ServerProviderEntry>;
  readonly view: AccountView;
  readonly position: number;
  readonly current: boolean;
  readonly now: number;
  readonly busy: boolean;
  readonly actions: AccountCardActions;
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
  const maskedEmail = auth.email ? maskEmail(auth.email) : null;
  const namedByAddress = Boolean((maskedEmail && account.includes(maskedEmail)) || (e.accountName && account === e.accountName && e.accountName.includes("@")));
  const who = signedIn ? [maskedEmail, auth.label].filter((item) => item && !account.includes(item)).join(" · ") : "";
  const paused = isPaused(e, view);
  const status = accountStatus(t, e, view, now);
  const isDefault = position === 1 && e.enabled;
  const credits = accountCredits(e);
  const resets = accountResetCredits(e);
  const windows = e.usage && e.usage.status !== "unavailable" && Array.isArray(e.usage.windows) ? shownQuotaWindows(e.driver, e.usage.windows) : [];
  return (
    <li data-account-card={e.instanceId} data-current={current ? "" : undefined} data-paused={paused ? "" : undefined}>
      <div data-account-head="">
        <Logo icon={iconOf(e)} size={20} accountIndex={position} />
        {renaming ? (
          <RenameForm name={e.displayName ?? ""} placeholder={e.accountName ?? ""} label={t("providers.account.nameLabel")} save={t("providers.action.save")} busy={busy}
            onSave={(name) => { stopRenaming(); if (name !== (e.displayName ?? "")) actions.onRename(e.instanceId, name); }} onCancel={stopRenaming} />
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
          : !paused && actions.onSetDefault && !usesApiKey(e) ? (
            <button type="button" data-account-set-default="" disabled={busy} aria-label={t("providers.account.setDefaultAria", { account, provider: parts.name })}
              onClick={() => actions.onSetDefault?.(e.instanceId)}>{t("providers.account.setDefault")}</button>
          ) : null}
        {actions.onMove ? ([-1, 1] as const).map((step) => {
          const label = t(step < 0 ? "providers.account.moveUp" : "providers.account.moveDown", { account });
          return (
            <HintTooltip key={step} label={label}>
              <button type="button" data-account-icon="" data-account-move={step < 0 ? "up" : "down"} aria-label={label}
                disabled={busy || !actions.canMove(e.instanceId, step)} onClick={() => actions.onMove?.(e.instanceId, step)}>
                <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true"><path d={step < 0 ? "m6 15 6-6 6 6" : "m6 9 6 6 6-6"} fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" /></svg>
              </button>
            </HintTooltip>
          );
        }) : null}
      </div>
      <div data-account-state=""><DotMark dot={status.dot} /><span>{[paused || !who ? null : who, status.word ?? (who ? null : providerState(e).word)].filter(Boolean).join(" · ")}</span></div>
      {paused ? null : <AccountHealthNote e={e} entries={accounts} now={now} />}
      {e.enabled && windows.length > 0 ? (
        <div data-account-windows="">
          {windows.map((w) => <UsageWindowBar key={w.id} window={w} now={now} stale={e.usage?.status === "stale"} named />)}
        </div>
      ) : null}
      {credits ? <div data-account-credit="extra">{t("providers.account.extraCredits", { amount: credits.unlimited ? t("providers.account.creditsUnlimited") : credits.balance ?? t("providers.account.creditsAvailable") })}</div> : null}
      {resets > 0 ? <div data-account-credit="reset">{t("providers.account.resetCredits", { count: resets })}</div> : null}
      <div data-account-actions="">
        <Button disabled={busy} onClick={() => actions.onPause(e.instanceId, !paused)} label={t(paused ? "providers.account.resumeAria" : "providers.account.pauseAria", { account })}>
          {t(paused ? "providers.account.resume" : "providers.account.pause")}
        </Button>
        {signedIn && auth.canLogout ? <Button disabled={busy} label={t("providers.account.signOutOnly", { account })} onClick={() => actions.onSignOut(e.instanceId)}>{namedByAddress ? t("providers.auth.signOut") : t("providers.account.signOutOnly", { account })}</Button> : null}
        {e.instanceId === e.driver ? null : <Button danger actionId="delete-account" disabled={busy} label={t("providers.account.deleteAria", { account })} onClick={() => actions.onDelete(e.instanceId)}>{t("providers.account.delete")}</Button>}
      </div>
    </li>
  );
}

function RenameForm({ name, placeholder, label, save, busy, onSave, onCancel }: {
  readonly name: string; readonly placeholder: string; readonly label: string; readonly save: string; readonly busy: boolean;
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
    <form {...imeForm} data-account-rename="" onSubmit={(event) => { event.preventDefault(); if (!busy) onSave(trimmed); }}>
      <input aria-label={label} value={draft} placeholder={placeholder} maxLength={60} autoComplete="off" onChange={(event) => setDraft(event.currentTarget.value)}
        ref={(node) => { if (node && !focused.current) { focused.current = true; node.focus(); node.select(); } }} />
      <button type="submit" disabled={busy}>{save}</button>
    </form>
  );
}
