// The model picker's account controls, for a provider with two or more accounts: the pill in the list header, its menu
// (a row moves only this thread, "Set default" changes the provider's default in one click) and the bar that says this
// thread runs on another account than the default.
import type { KeyboardEvent, RefObject } from "react";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { accountRemaining, usesApiKey } from "./accounts.ts";
import { CaretGlyph, CheckGlyph } from "./composerGlyphs.tsx";
import { moveFocus } from "./composerChoices.tsx";
import { DotMark } from "./ui.tsx";
import { providerState, titleParts } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";
import "./accounts.css";

/** Where the picked model applies, for the bar's wording. */
export type AccountScope = "thread" | "here";

export function useAccountName() {
  const t = useWebT();
  return (e: ServerProviderEntry, position: number) => titleParts(e).account ?? t("providers.detail.accountN", { count: position });
}

export function AccountSwitcherPill({ account, position, open, now, buttonRef, onToggle }: {
  readonly account: ServerProviderEntry;
  readonly position: number;
  readonly open: boolean;
  readonly now: number;
  readonly buttonRef: RefObject<HTMLButtonElement | null>;
  readonly onToggle: () => void;
}) {
  const t = useWebT();
  const name = useAccountName()(account, position);
  const left = accountRemaining(account, now);
  return (
    <button ref={buttonRef} type="button" data-account-pill="" aria-haspopup="menu" aria-expanded={open}
      aria-label={[t("providers.account.switchAria", { provider: titleParts(account).name, account: name }), left === null ? null : t("providers.usage.left", { percent: left })].filter(Boolean).join(", ")}
      onClick={onToggle}>
      <DotMark dot={providerState(account).dot} />
      <span data-account-pill-name="">{name}</span>
      {left === null ? null : <span data-account-left="">{left}%</span>}
      <CaretGlyph />
    </button>
  );
}

export function AccountMenu({ accounts, active, now, onPick, onSetDefault, onClose, buttonRef }: {
  readonly accounts: ReadonlyArray<ServerProviderEntry>;
  readonly active: string;
  readonly now: number;
  readonly onPick: (e: ServerProviderEntry) => void;
  /** Null while the order cannot be saved, or for another machine's accounts. */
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
  return (
    <div role="menu" aria-label={t("providers.account.menuLabel", { provider })} data-account-menu="" onKeyDown={onKeyDown}
      onBlur={(e) => { const to = e.relatedTarget as Node | null; if (to && !e.currentTarget.contains(to) && to !== buttonRef.current) onClose(false); }}
      ref={(node) => { if (node && !node.contains(document.activeElement)) node.querySelector<HTMLButtonElement>('[aria-checked="true"]')?.focus({ preventScroll: true }); }}>
      {accounts.map((e, i) => {
        const name = nameOf(e, i + 1);
        const left = accountRemaining(e, now);
        const state = providerState(e);
        const on = e.instanceId === active;
        return (
          <div key={e.instanceId} role="none" data-account-menu-row={e.instanceId}>
            <button type="button" role="menuitemradio" aria-checked={on} data-choice-row={e.instanceId} tabIndex={on ? 0 : -1} disabled={!e.enabled}
              onClick={() => onPick(e)}>
              <DotMark dot={state.dot} />
              <span data-account-menu-name="">{name}</span>
              <span data-account-left="">{!e.enabled ? t("providers.account.paused") : state.need !== "none" ? state.word : left === null ? "" : left + "%"}</span>
              <span data-choice-check="" aria-hidden="true">{on ? <CheckGlyph /> : null}</span>
            </button>
            {i === 0 ? <span data-account-default="">{t("providers.account.default")}</span>
              : onSetDefault && e.enabled && !usesApiKey(e) ? (
                <button type="button" role="menuitem" data-account-set-default="" tabIndex={on ? 0 : -1} aria-label={t("providers.account.setDefaultAria", { account: name, provider })}
                  onClick={() => onSetDefault(e)}>{t("providers.account.setDefault")}</button>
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
