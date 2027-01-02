// What the host may do between accounts by itself: one inline row per choice, saved with one click. Shown only for a host
// that keeps these settings (hostAccounts.ts). A choice the host stores without acting on it yet says so in its note.
import "../i18n/groups/providers.ts";
import type { ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { isProviderAutoSwitchOptedOut } from "../usage/statusBarUsageModel.ts";
import { baseWireInstance } from "./baseWireInstance.ts";
import { useAction, useProviderCall } from "./context.tsx";
import type { AccountPolicy } from "./hostAccounts.ts";
import { Section, Toggle } from "./ui.tsx";
import type { ServerProviderEntry } from "./wire.ts";
import "./accounts.css";

const RUNNING_SWITCH_CHOICES = ["ask", "restart", "keep"] as const;

const RUNNING_LABEL = {
  ask: "providers.policy.runningAsk",
  restart: "providers.policy.runningRestart",
  keep: "providers.policy.runningKeep",
} as const;

export function AccountPolicyRows({
  entry = null,
  accounts = null,
  driver,
  several,
  policy,
  onChange,
}: {
  readonly entry?: ServerProviderEntry | null;
  readonly accounts?: ReadonlyArray<ServerProviderEntry> | null;
  readonly driver: string;
  /** With one account only its own spending is a choice. */
  readonly several: boolean;
  readonly policy: AccountPolicy;
  /** Saves one setting, which shows at once and goes back when the host refuses; null while it cannot be saved. */
  readonly onChange: ((patch: Partial<AccountPolicy>) => void) | null;
}) {
  const t = useWebT();
  const call = useProviderCall();
  const act = useAction();
  if (!several && driver !== "codex") return null;
  const providerAutoSwitch = accounts ? !isProviderAutoSwitchOptedOut(accounts, driver) : true;
  const saveProviderAutoSwitch = (on: boolean) => {
    if (!entry) return;
    // The host propagates `autoSwitchAccount` atomically across all sibling accounts of this
    // provider in one save, so writing the viewed entry avoids redundant sibling restarts.
    void act.run("auto-switch-provider", () =>
      call("goat2.setProviderInstance", {
        ...baseWireInstance(entry),
        config: { autoSwitchAccount: on ? "true" : "false" },
      }),
    );
  };
  // claudeOAuthUsageChecks has no row: the host asks Claude Code for the limits whatever it says (goat2-engine-claude
  // probe.rs), so a switch for it would claim something that is not so.
  const row = (key: "automaticAccountSwitching" | "excludeApiKeysFromAutoSwitch" | "codexAllowExtraCredits", label: string, note: string) => (
    <PolicyRow label={label} note={note}>
      <Toggle on={policy[key]} disabled={onChange === null} label={label} onChange={(on) => onChange?.({ [key]: on })} />
    </PolicyRow>
  );
  return (
    <Section title={t("providers.policy.title")}>
      <div data-account-policy="">
        {several ? row("automaticAccountSwitching", t("providers.policy.autoSwitch"), t("providers.policy.autoSwitchTerms")) : null}
        {several && entry !== null ? (
          <PolicyRow
            label={t("providers.policy.providerAutoSwitch")}
            note={t("providers.policy.providerAutoSwitchNote")}
          >
            <Toggle
              on={providerAutoSwitch && policy.automaticAccountSwitching}
              disabled={!policy.automaticAccountSwitching}
              label={t("providers.policy.providerAutoSwitch")}
              onChange={saveProviderAutoSwitch}
            />
          </PolicyRow>
        ) : null}
        {several ? row("excludeApiKeysFromAutoSwitch", t("providers.policy.excludeApiKeys"), t("providers.policy.excludeApiKeysNote")) : null}
        {driver === "codex" ? row("codexAllowExtraCredits", t("providers.policy.extraCredits"), t("providers.policy.extraCreditsNote")) : null}
        {several ? (
          <PolicyRow label={t("providers.policy.running")} note={t("providers.policy.runningNote")}>
            <select aria-label={t("providers.policy.running")} value={policy.runningSessionSwitchPolicy} disabled={onChange === null}
              onChange={(event) => { const next = RUNNING_SWITCH_CHOICES.find((x) => x === event.target.value); if (next) onChange?.({ runningSessionSwitchPolicy: next }); }}>
              {RUNNING_SWITCH_CHOICES.map((x) => <option key={x} value={x}>{t(RUNNING_LABEL[x])}</option>)}
            </select>
          </PolicyRow>
        ) : null}
      </div>
    </Section>
  );
}

function PolicyRow({ label, note, children }: { readonly label: string; readonly note: string; readonly children: ReactNode }) {
  return (
    <div data-account-policy-row="">
      <div><span>{label}</span><small>{note}</small></div>
      {children}
    </div>
  );
}
