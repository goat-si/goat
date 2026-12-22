// How GOAT may move between accounts by itself: one inline row per choice, saved with one click. A row shows only when the
// host states that setting, so nothing here is a switch without an effect. Names follow HostSettings.
import type { ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { Toggle } from "./ui.tsx";
import "./accounts.css";

export const RUNNING_SWITCH_CHOICES = ["ask", "restart", "keep"] as const;
export type RunningSessionSwitchPolicy = (typeof RUNNING_SWITCH_CHOICES)[number];

export interface AccountPolicy {
  readonly automaticAccountSwitching?: boolean;
  readonly excludeApiKeysFromAutoSwitch?: boolean;
  readonly codexAllowExtraCredits?: boolean;
  /** Off is "passive only": limits come from normal use, never from a request GOAT sends to check them. */
  readonly claudeOAuthUsageChecks?: boolean;
  readonly runningSessionSwitchPolicy?: RunningSessionSwitchPolicy;
}

const RUNNING_LABEL = {
  ask: "providers.policy.runningAsk",
  restart: "providers.policy.runningRestart",
  keep: "providers.policy.runningKeep",
} as const;

export function AccountPolicyRows({ driver, policy, onChange }: {
  readonly driver: string;
  readonly policy: AccountPolicy;
  /** Saves one setting; the caller shows it at once and puts it back when the host refuses. */
  readonly onChange: (patch: AccountPolicy) => void;
}) {
  const t = useWebT();
  const auto = policy.automaticAccountSwitching;
  const running = policy.runningSessionSwitchPolicy;
  return (
    <div data-account-policy="">
      {auto === undefined ? null : (
        <PolicyRow label={t("providers.policy.autoSwitch")} note={t("providers.policy.autoSwitchTerms")}>
          <Toggle on={auto} label={t("providers.policy.autoSwitch")} onChange={(on) => onChange({ automaticAccountSwitching: on })} />
        </PolicyRow>
      )}
      {policy.excludeApiKeysFromAutoSwitch === undefined ? null : (
        <PolicyRow label={t("providers.policy.excludeApiKeys")} note={t("providers.policy.excludeApiKeysNote")}>
          <Toggle on={policy.excludeApiKeysFromAutoSwitch} disabled={auto !== true} label={t("providers.policy.excludeApiKeys")} onChange={(on) => onChange({ excludeApiKeysFromAutoSwitch: on })} />
        </PolicyRow>
      )}
      {driver !== "codex" || policy.codexAllowExtraCredits === undefined ? null : (
        <PolicyRow label={t("providers.policy.extraCredits")} note={t("providers.policy.extraCreditsNote")}>
          <Toggle on={policy.codexAllowExtraCredits} label={t("providers.policy.extraCredits")} onChange={(on) => onChange({ codexAllowExtraCredits: on })} />
        </PolicyRow>
      )}
      {driver !== "claudeAgent" || policy.claudeOAuthUsageChecks === undefined ? null : (
        <PolicyRow label={t("providers.policy.passiveOnly")} note={t("providers.policy.passiveOnlyNote")}>
          <Toggle on={!policy.claudeOAuthUsageChecks} label={t("providers.policy.passiveOnly")} onChange={(on) => onChange({ claudeOAuthUsageChecks: !on })} />
        </PolicyRow>
      )}
      {running === undefined ? null : (
        <PolicyRow label={t("providers.policy.running")} note={t("providers.policy.runningNote")}>
          <select aria-label={t("providers.policy.running")} value={running}
            onChange={(event) => { const next = RUNNING_SWITCH_CHOICES.find((x) => x === event.target.value); if (next) onChange({ runningSessionSwitchPolicy: next }); }}>
            {RUNNING_SWITCH_CHOICES.map((x) => <option key={x} value={x}>{t(RUNNING_LABEL[x])}</option>)}
          </select>
        </PolicyRow>
      )}
    </div>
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
