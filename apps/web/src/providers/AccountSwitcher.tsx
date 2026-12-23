// The model picker's account controls, for a provider with two or more accounts: the pill in the list header, its menu
// (a row moves only this thread, "Set default" changes the provider's default in one click) and the bar that says this
// thread runs on another account than the default.
import "../i18n/groups/providers.ts";
import type { KeyboardEvent, MouseEvent, RefObject } from "react";
import { flushSync } from "react-dom";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { accountStatus } from "./accountHealth.tsx";
import { accountRemaining, refusesWork, usesApiKey, type AccountView } from "./accounts.ts";
import { CaretGlyph, CheckGlyph } from "./composerGlyphs.tsx";
import { moveFocus } from "./composerChoices.tsx";
import { DotMark } from "./ui.tsx";
import { titleParts } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";
import "./accounts.css";

/** Where the picked model applies, for the bar's wording. */
export type AccountScope = "thread" | "here";

export function useAccountName() {
  const t = useWebT();
  return (e: ServerProviderEntry, position: number) => titleParts(e).account ?? t("providers.detail.accountN", { count: position });
}

export function AccountSwitcherPill({ account, view, position, open, now, buttonRef, onToggle }: {
  readonly account: ServerProviderEntry;
  readonly view: AccountView;
  readonly position: number;
  readonly open: boolean;
  readonly now: number;
  readonly buttonRef: RefObject<HTMLButtonElement | null>;
  readonly onToggle: () => void;
}) {
  const t = useWebT();
  const name = useAccountName()(account, position);
  const status = accountStatus(t, account, view, now);
  const left = status.word === null ? accountRemaining(account, now) : null;
  return (
    <button ref={buttonRef} type="button" data-account-pill="" aria-haspopup="menu" aria-expanded={open}
      aria-label={[t("providers.account.switchAria", { provider: titleParts(account).name, account: name }), status.word, left === null ? null : t("providers.usage.left", { percent: left })].filter(Boolean).join(", ")}
      onClick={onToggle}>
      <DotMark dot={status.dot} />
      <span data-account-pill-name="">{name}</span>
      {status.word ? <span data-account-left="">{status.word}</span> : left === null ? null : <span data-account-left="">{left}%</span>}
      <CaretGlyph />
    </button>
  );
}

export function AccountMenu({ accounts, view, active, now, onPick, onSetDefault, onClose, buttonRef }: {
  readonly accounts: ReadonlyArray<ServerProviderEntry>;
  readonly view: AccountView;
  readonly active: string;
  readonly now: number;
  readonly onPick: (e: ServerProviderEntry) => void;
  /** Null while the default cannot be saved. */
  readonly onSetDefault: ((e: ServerProviderEntry) => void) | null;
  readonly onClose: (refocus: boolean) => void;
  readonly buttonRef: RefObject<HTMLButtonElement | null>;
}) {
  const t = useWebT();
  const nameOf = useAccountName();
  const provider = accounts[0] ? titleParts(accounts[0]).name : "";
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (isImeComposingEvent(e)) return;
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(true); return; }
    // Right goes from an account to its "Set default", Left goes back.
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
      const row = document.activeElement?.closest("[data-account-menu-row]");
      const target = row?.querySelector<HTMLButtonElement>(e.key === "ArrowRight" ? "[data-account-set-default]" : "[data-choice-row]");
      if (target) { e.preventDefault(); e.stopPropagation(); target.focus(); }
      return;
    }
    moveFocus(e);
  };
  // The button goes once its account is the default; the focus stays on that account's row.
  const makeDefault = (event: MouseEvent<HTMLElement>, e: ServerProviderEntry) => {
    const menu = event.currentTarget.closest("[data-account-menu]");
    flushSync(() => onSetDefault?.(e));
    menu?.querySelector<HTMLElement>('[data-choice-row="' + CSS.escape(e.instanceId) + '"]')?.focus();
  };
  return (
    <div role="menu" aria-label={t("providers.account.menuLabel", { provider })} data-account-menu="" onKeyDown={onKeyDown}
      onBlur={(e) => { const to = e.relatedTarget as Node | null; if (to && !e.currentTarget.contains(to) && to !== buttonRef.current) onClose(false); }}
      ref={(node) => { if (node && !node.contains(document.activeElement)) node.querySelector<HTMLButtonElement>('[aria-checked="true"]')?.focus({ preventScroll: true }); }}>
      {accounts.map((e, i) => {
        const name = nameOf(e, i + 1);
        const left = accountRemaining(e, now);
        const status = accountStatus(t, e, view, now);
        const refused = refusesWork(e, view);
        const on = e.instanceId === active;
        return (
          <div key={e.instanceId} role="none" data-account-menu-row={e.instanceId}>
            <button type="button" role="menuitemradio" aria-checked={on} data-choice-row={e.instanceId} tabIndex={on ? 0 : -1} disabled={refused}
              onClick={() => onPick(e)}>
              <DotMark dot={status.dot} />
              <span data-account-menu-name="">{name}</span>
              <span data-account-left="">{status.word ?? (left === null ? "" : left + "%")}</span>
              <span data-choice-check="" aria-hidden="true">{on ? <CheckGlyph /> : null}</span>
            </button>
            {i === 0 ? <span data-account-default="">{t("providers.account.default")}</span>
              : onSetDefault && !refused && !usesApiKey(e) ? (
                <button type="button" role="menuitem" data-account-set-default="" tabIndex={on ? 0 : -1} aria-label={t("providers.account.setDefaultAria", { account: name, provider })}
                  onClick={(event) => makeDefault(event, e)}>{t("providers.account.setDefault")}</button>
              ) : null}
          </div>
        );
      })}
    </div>
  );
}

export function AccountOverrideBar({ name, scope, onSaveDefault, onRevert }: {
  readonly name: string;
  readonly scope: AccountScope;
  readonly onSaveDefault: (() => void) | null;
  /** Null while the default account cannot run this model. */
  readonly onRevert: (() => void) | null;
}) {
  const t = useWebT();
  return (
    <div data-account-override-bar="">
      <span>{t(scope === "thread" ? "providers.account.threadOnly" : "providers.account.hereOnly", { account: name })}</span>
      {onSaveDefault ? <button type="button" data-account-save-default="" onClick={onSaveDefault}>{t("providers.account.saveDefault")}</button> : null}
      {onRevert ? <button type="button" data-account-revert="" onClick={onRevert}>{t("providers.account.revert")}</button> : null}
    </div>
  );
}
