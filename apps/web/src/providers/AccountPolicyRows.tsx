// What the host may do between accounts by itself: one inline row per choice, saved with one click. Shown only for a host
// that keeps these settings (hostAccounts.ts). A choice the host stores without acting on it yet says so in its note.
import "../i18n/groups/providers.ts";
import type { ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import type { AccountPolicy } from "./hostAccounts.ts";
import { Section, Toggle } from "./ui.tsx";
import "./accounts.css";

const RUNNING_SWITCH_CHOICES = ["ask", "restart", "keep"] as const;

const RUNNING_LABEL = {
  ask: "providers.policy.runningAsk",
  restart: "providers.policy.runningRestart",
  keep: "providers.policy.runningKeep",
} as const;

export function AccountPolicyRows({ driver, several, policy, onChange }: {
  readonly driver: string;
  /** With one account only its own spending is a choice. */
  readonly several: boolean;
  readonly policy: AccountPolicy;
  /** Saves one setting, which shows at once and goes back when the host refuses; null while it cannot be saved. */
  readonly onChange: ((patch: Partial<AccountPolicy>) => void) | null;
}) {
  const t = useWebT();
  if (!several && driver !== "codex") return null;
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
