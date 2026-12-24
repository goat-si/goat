// One provider in the welcome's list: its state in words and the one next step for it (welcomeSetupStep). What GOAT cannot
// do itself shows the command to run, Copy and Check again right here, so no state ends without a way on.
import "../i18n/groups/providers.ts";
import { useState, type MouseEvent, type ReactNode } from "react";
import { hasDesktopOpener } from "../auth/signInTab.ts";
import { CheckIcon, CopyIcon, RefreshCwIcon } from "../components/solar/index.tsx";
import { HintTooltip } from "../HintTooltip.tsx";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { observeVisibleAnimation } from "../lib/visibleAnimation.ts";
import { Logo } from "../providers/ui.tsx";
import { iconOf, providerState, title } from "../providers/view.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { safeHttpUrl } from "../lib/safeHttpUrl.ts";
import { openSafeExternalUrl } from "../settings/safeExternalUrl.ts";
import {
  NO_REINSTALL,
  welcomeCliInstallCommand,
  welcomeCliSignInCommand,
  welcomeDetectionBadge,
  welcomeInstallState,
  welcomeSetupStep,
  type WelcomeInstallState,
  type WelcomeSetupStep,
} from "./welcomeProviders.logic.ts";

const NAMES: Readonly<Record<string, string>> = { claudeAgent: "Claude", codex: "Codex", antigravity: "Antigravity" };
const GUIDES: Readonly<Record<string, string>> = {
  claudeAgent: "https://code.claude.com/docs/en/setup",
  codex: "https://developers.openai.com/codex/quickstart/",
  antigravity: "https://antigravity.google/docs/getting-started?tab=cli",
};

/** Where to read on: the guide GOAT knows, else the page the provider itself names. */
const guideOf = (driver: string, entry: ServerProviderEntry | undefined): string | null =>
  GUIDES[driver] ?? safeHttpUrl(entry?.setup?.documentationUrl ?? "") ?? null;

/** The word under the name; an install has its own words. */
const STEP_WORD: Readonly<Record<Exclude<WelcomeSetupStep, "install" | "install_manual">, WebTranslationKey>> = {
  checking: "welcome.providers.checking",
  turn_on: "providers.state.off",
  sign_in: "welcome.providers.connect",
  sign_in_manual: "welcome.providers.connect",
  sign_in_check: "welcome.providers.signInUnchecked",
  repair: "providers.state.needsRepair",
  repair_manual: "providers.state.needsRepair",
  attention: "welcome.providers.attention",
  no_models: "welcome.providers.noModels",
  recheck: "welcome.providers.unknown",
  ready: "welcome.providers.connected",
  ready_unverified: "welcome.providers.unverified",
};

export function openExternal(url: string) {
  return (event: MouseEvent<HTMLAnchorElement>) => {
    if (!hasDesktopOpener()) return;
    event.preventDefault();
    openSafeExternalUrl(url);
  };
}

function installPhaseLabel(
  tr: (key: WebTranslationKey, vars?: Readonly<Record<string, string | number>>) => string,
  name: string,
  state: Extract<WelcomeInstallState, { kind: "installing" }>,
): string {
  if (state.message && state.percent === null) return state.message;
  const target = state.version ? `${name} ${state.version}` : name;
  const keys: readonly [WebTranslationKey, WebTranslationKey] =
    state.phase === "downloading"
      ? ["providers.install.downloading", "providers.install.downloadingPercent"]
      : state.phase === "extracting"
        ? ["providers.install.unpacking", "providers.install.unpackingPercent"]
        : ["providers.install.verifying", "providers.install.verifyingPercent"];
  return state.percent === null
    ? tr(keys[0], { name: target })
    : tr(keys[1], { name: target, percent: state.percent });
}

function CommandLine({ command }: { readonly command: string }) {
  const tr = useWebT();
  const [copied, setCopied] = useState<"copied" | "failed" | null>(null);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(command);
      setCopied("copied");
    } catch {
      setCopied("failed");
    }
  };
  return (
    <>
      <div className="welcome-provider-cmd-row">
        <code className="welcome-provider-code">{command}</code>
        <button type="button" className="welcome-provider-compact-btn" onClick={() => void copy()}>
          {copied === "copied" ? (
            <CheckIcon className="welcome-provider-btn-icon" aria-hidden="true" />
          ) : (
            <CopyIcon className="welcome-provider-btn-icon" aria-hidden="true" />
          )}
          <span>{tr(copied === "copied" ? "providers.action.copied" : "welcome.providers.copyCommand")}</span>
        </button>
      </div>
      {copied === "failed" ? <span className="welcome-provider-error-text" role="alert">{tr("botHome.copyFailed")}</span> : null}
    </>
  );
}

export interface WelcomeProviderRowProps {
  readonly driver: string;
  readonly entry: ServerProviderEntry | undefined;
  /** One of the three named providers; the others were found on this computer. */
  readonly named: boolean;
  /** The host's list is here; without it nothing is known about any provider. */
  readonly available: boolean;
  /** The host's list is on its way. */
  readonly loading: boolean;
  /** Something is running, here or in another row. */
  readonly busy: boolean;
  readonly startingInstall: boolean;
  readonly verifyingInstall: boolean;
  /** The operation to cancel, when the entry does not name it yet. */
  readonly startedOperationId: string;
  readonly error: string | null;
  readonly onInstall: (entry: ServerProviderEntry) => void;
  readonly onCancelInstall: (entry: ServerProviderEntry, operationId: string) => void;
  readonly onSignIn: (entry: ServerProviderEntry) => void;
  readonly onTurnOn: (entry: ServerProviderEntry) => void;
  readonly onRecheck: (entry: ServerProviderEntry | undefined) => void;
  readonly onOpen: (entry: ServerProviderEntry) => void;
}

export function WelcomeProviderRow(props: WelcomeProviderRowProps) {
  const { driver, entry, named, available, loading, busy, startingInstall, verifyingInstall, error } = props;
  const tr = useWebT();
  const label = entry ? title(entry) : NAMES[driver] ?? driver;
  const guide = guideOf(driver, entry);
  const running = entry ? providerState(entry) : null;
  const active = available && running?.busy ? running : null;
  const step = available ? welcomeSetupStep(entry) : null;
  const badge = welcomeDetectionBadge(entry, available);
  const install = welcomeInstallState(entry);
  const waiting = active !== null || verifyingInstall;
  const missing = step === "install" || step === "install_manual";
  const failed = !waiting && missing && (install.kind === "failed" || error !== null);
  const operationId = (install.kind === "installing" ? install.operationId : null) || props.startedOperationId;

  const word = startingInstall
    ? tr("welcome.providers.installStarting")
    : verifyingInstall
      ? tr("welcome.providers.installVerifying")
      : active
        ? active.word
        : failed
          ? tr("providers.install.failed", { name: label })
          : step === "install"
            ? tr("providers.badge.oneClick")
            : step === "install_manual"
              ? null // The badge next to the name already says "Not installed".
              : tr(step === null ? "welcome.providers.unknown" : STEP_WORD[step]);

  /** Opens the details; possible while something else runs. */
  const details = (entry: ServerProviderEntry) => <button type="button" onClick={() => props.onOpen(entry)}>{tr("welcome.providers.setupAction")}</button>;
  const run = (text: WebTranslationKey, onClick: () => void, primary = true) => (
    <button type="button" className={primary ? "welcome-provider-primary-btn" : undefined} disabled={busy} onClick={onClick}>{tr(text)}</button>
  );
  const action = (): ReactNode => {
    if (!available) return null;
    if (!entry) {
      return guide ? <a href={guide} target="_blank" rel="noreferrer" onClick={openExternal(guide)}>{tr("welcome.providers.installGuide")}</a> : null;
    }
    if (active) return details(entry);
    if (verifyingInstall) return null;
    switch (step) {
      case "turn_on":
        return run("welcome.providers.turnOnAction", () => props.onTurnOn(entry));
      case "install":
        return run(failed ? "providers.action.retry" : "welcome.providers.installAction", () => props.onInstall(entry), !failed);
      case "install_manual":
        return guide ? (
          <HintTooltip label={tr("welcome.providers.installGuide")} describe>
            <a href={guide} target="_blank" rel="noreferrer" onClick={openExternal(guide)}>{tr("welcome.providers.installAction")}</a>
          </HintTooltip>
        ) : null;
      case "repair":
        return run("providers.action.reinstall", () => props.onInstall(entry));
      case "sign_in":
      case "sign_in_check":
        return run("welcome.providers.connectAction", () => props.onSignIn(entry));
      case "checking":
        return null;
      case "sign_in_manual":
        return welcomeCliSignInCommand(driver, [entry]) === null ? details(entry) : null;
      case "ready":
        // A named provider that works needs nothing; one GOAT found has its details one press away.
        return named ? null : details(entry);
      default:
        return details(entry);
    }
  };

  return (
    <li className="welcome-provider-row" data-welcome-provider-driver={driver} data-welcome-step={step ?? undefined}>
      <div className="welcome-provider-main">
        <Logo icon={entry ? iconOf(entry) : { driver }} tile={32} />
        <span className="welcome-provider-name">
          <span className="welcome-provider-title-row">
            <strong>{label}</strong>
            {badge.kind === "installed" ? (
              <span className="welcome-provider-badge" data-detection-badge="installed">
                <CheckIcon className="welcome-provider-badge-icon" aria-hidden="true" />
                <span>{tr("providers.badge.installed")}</span>
                {badge.version ? <span className="welcome-provider-version">{`v${badge.version}`}</span> : null}
              </span>
            ) : badge.kind === "not_installed" ? (
              <span className="welcome-provider-badge welcome-provider-badge-muted" data-detection-badge="not_installed">
                {tr("providers.badge.notInstalled")}
              </span>
            ) : null}
          </span>
          {loading ? (
            <span className="welcome-provider-status-checking">
              <span ref={observeVisibleAnimation} className="welcome-provider-skeleton" data-welcome-provider-skeleton="" aria-hidden="true" />
              <span className="welcome-provider-status-text">{tr("welcome.providers.checking")}</span>
            </span>
          ) : word ? (
            <span className="welcome-provider-status-text">
              {(step === "sign_in" || step === "sign_in_manual") && !waiting ? <i className="welcome-provider-signin-dot" aria-hidden="true" /> : null}
              {word}
            </span>
          ) : null}
        </span>
        <span className="welcome-provider-row-action">{action()}</span>
      </div>

      {available && entry && install.kind === "installing" ? (
        <div className="welcome-provider-subpanel welcome-provider-progress" data-welcome-install-progress={entry.instanceId}>
          <div className="welcome-provider-progress-top">
            <span className="welcome-provider-progress-label">{installPhaseLabel(tr, label, install)}</span>
            <button
              type="button"
              className="welcome-provider-compact-btn"
              disabled={busy || operationId.length === 0}
              onClick={() => props.onCancelInstall(entry, operationId)}
            >
              {tr("providers.action.cancel")}
            </button>
          </div>
          <div
            className="welcome-provider-progress-track"
            role="progressbar"
            aria-label={installPhaseLabel(tr, label, install)}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={install.percent ?? undefined}
            aria-valuetext={installPhaseLabel(tr, label, install)}
          >
            <div
              ref={install.percent === null ? observeVisibleAnimation : undefined}
              className={install.percent === null ? "welcome-provider-progress-fill welcome-provider-progress-indeterminate" : "welcome-provider-progress-fill"}
              style={install.percent === null ? undefined : { width: `${install.percent}%` }}
            />
          </div>
          {error ? <p className="welcome-provider-error-text" role="alert"><HostErrorText message={error} /></p> : null}
        </div>
      ) : null}

      {step !== null && !waiting ? <StepHelp {...props} step={step} failed={failed} installMessage={install.kind === "failed" ? install.message : null} label={label} /> : null}
    </li>
  );
}

/** Under the row: why, and what to do where GOAT cannot do it alone. */
function StepHelp({ driver, entry, error, step, failed, installMessage, label, onRecheck, busy }: WelcomeProviderRowProps & {
  readonly step: WelcomeSetupStep;
  readonly failed: boolean;
  readonly installMessage: string | null;
  readonly label: string;
}) {
  const tr = useWebT();
  const guide = guideOf(driver, entry);
  const installCommand = welcomeCliInstallCommand(driver);
  const signInCommand = welcomeCliSignInCommand(driver, entry ? [entry] : null);
  const reason = entry?.probe.auth.action?.message ?? entry?.probe.message ?? null;
  const broken = step === "repair" || step === "repair_manual";
  // The host's reason, where the row's word alone does not say what is wrong.
  const byHand = step === "sign_in_manual" && signInCommand === null;
  const reinstall = step === "repair" && entry?.install?.phase === "failed" ? entry.install.message ?? tr("providers.install.failed", { name: label }) : null;
  const told = reinstall ?? (broken || byHand || step === "attention" || step === "recheck" || step === "sign_in_check" ? reason : null);
  const why = error ?? (failed ? installMessage : told) ?? (entry ? null : tr("welcome.providers.notListed", { name: label }));
  // The last reinstall can have failed for another reason than the one the check gives now.
  const alsoTold = reinstall !== null && error === null && reason !== null && reason !== reinstall ? reason : null;
  const command =
    step === "sign_in_manual" ? signInCommand : failed || step === "install_manual" || (step === "repair_manual" && !NO_REINSTALL.has(driver)) || !entry ? installCommand : null;
  const recheck = step === "install_manual" || step === "repair_manual" || step === "sign_in_manual" || step === "sign_in_check" || step === "recheck" || step === "no_models";
  const showGuide = guide !== null && (byHand || failed || step === "repair_manual");
  if (step === "ready" || step === "ready_unverified") return null;
  if (why === null && command === null && !recheck && !showGuide) return null;
  const alarming = failed || broken || error !== null;
  return (
    <div
      className={alarming ? "welcome-provider-subpanel welcome-provider-error-box" : "welcome-provider-subpanel"}
      data-welcome-step-help={step}
      {...(failed && entry ? { "data-welcome-install-error": entry.instanceId } : {})}
    >
      {why !== null ? (
        <p className={alarming ? "welcome-provider-error-text" : "welcome-provider-fallback-hint"} role={alarming ? "alert" : undefined}><HostErrorText message={why} /></p>
      ) : failed ? (
        <p className="welcome-provider-error-text" role="alert">{tr("providers.install.failed", { name: label })}</p>
      ) : null}
      {alsoTold !== null ? <p className="welcome-provider-error-text"><HostErrorText message={alsoTold} /></p> : null}
      {command !== null ? <span className="welcome-provider-fallback-hint">{tr("welcome.providers.manualInstallHint")}</span> : null}
      {byHand && guide !== null ? <span className="welcome-provider-fallback-hint">{tr("welcome.providers.manualGuide")}</span> : null}
      {command !== null ? <CommandLine command={command} /> : null}
      {recheck || showGuide ? (
        <div className="welcome-provider-help-actions">
          {recheck ? (
            <button type="button" className="welcome-provider-compact-btn" disabled={busy} onClick={() => onRecheck(entry)}>
              <RefreshCwIcon className="welcome-provider-btn-icon" aria-hidden="true" />
              <span>{tr("welcome.providers.recheck")}</span>
            </button>
          ) : null}
          {showGuide && guide !== null ? (
            <a className="welcome-provider-inline-link" href={guide} target="_blank" rel="noreferrer" onClick={openExternal(guide)}>{tr("welcome.providers.openGuide")}</a>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
