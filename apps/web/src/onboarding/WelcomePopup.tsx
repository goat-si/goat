import { useEffect, useRef, useState } from "react";
import type { MachineIdentity } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { setWelcomeOpen } from "./identityEditorStore.ts";
import { OnboardingIdentity, type OnboardingIdentitySaveResult } from "./OnboardingIdentity.tsx";
import { WelcomeMachines } from "./WelcomeMachines.tsx";
import { WelcomeProviders } from "./WelcomeProviders.tsx";
import { WelcomePreferences } from "./WelcomePreferences.tsx";
import { WelcomeShell } from "./WelcomeShell.tsx";
import { readWelcomeSettings, writeWelcomeSettings } from "./welcomeSettings.ts";
import { primaryButtonStyle } from "./onboardingStyles.ts";

export const WELCOME_IN_PROGRESS_KEY = "goat2.welcome.inProgress";

export function readWelcomeInProgress(): boolean {
  try {
    return globalThis.localStorage?.getItem(WELCOME_IN_PROGRESS_KEY) === "1";
  } catch {
    return false;
  }
}

function writeWelcomeInProgress(active: boolean): void {
  try {
    if (active) globalThis.localStorage?.setItem(WELCOME_IN_PROGRESS_KEY, "1");
    else globalThis.localStorage?.removeItem(WELCOME_IN_PROGRESS_KEY);
  } catch {
    // Private mode: skip local resume marker.
  }
}

type Step = "loading" | "error" | "greeting" | "identity" | "machines" | "providers" | "preferences" | "ready" | "done" | "unsupported";
export function WelcomePopup({ client, identity, save, replay, onClose, onHome }: {
  readonly client: HostClient; readonly identity: MachineIdentity | null;
  readonly save: (input: { ownerName: string; machineName: string }) => Promise<OnboardingIdentitySaveResult>;
  readonly replay: boolean; readonly onClose: () => void; readonly onHome: () => void;
}) {
  const t = useWebT();
  const dismissed = useRef(false);
  const starting = useRef(false);
  const startedAt = useRef<string | null>(null);
  const identityConfirmed = identity !== null && !identity.needsConfirmation;
  const dismiss = () => {
    dismissed.current = true;
    writeWelcomeInProgress(false);
    setWelcomeOpen(false);
    onClose();
  };
  const [step, setStep] = useState<Step>(replay ? "providers" : "loading");
  const [retry, setRetry] = useState(0);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- Track welcome modal visibility for CodeJoinGate and load persisted progress on mount/retry.
  useEffect(() => {
    setWelcomeOpen(true);
    if (replay) return () => { setWelcomeOpen(false); };
    let active = true;
    void readWelcomeSettings(client).then((result) => {
      if (!active || dismissed.current) return;
      if (!result.ok) setStep(result.unsupported ? "unsupported" : "error");
      else if (result.value.onboardingCompletedAt) {
        writeWelcomeInProgress(false);
        setWelcomeOpen(false);
        setStep("done");
        onClose();
      } else if (result.value.onboardingStartedAt && identityConfirmed) {
        setStep("machines");
      } else if (result.value.onboardingStartedAt) {
        setStep("identity");
      } else {
        setStep("greeting");
      }
    }, () => { if (active && !dismissed.current) setStep("error"); });
    return () => { active = false; setWelcomeOpen(false); };
  }, [client, replay, retry]);
  if (step === "done") return null;
  if (step === "unsupported" && identity) return <div data-identity-overlay="" className="welcome-backdrop"><OnboardingIdentity identity={identity} mode="first_run" onCancel={dismiss} onSave={async (input) => { const result = await save(input); if (result.ok && !dismissed.current) { writeWelcomeInProgress(false); onClose(); } return result; }} /></div>;
  const start = async () => {
    if (starting.current) return;
    starting.current = true; setSaving(true); setError(false);
    if (startedAt.current === null) startedAt.current = new Date().toISOString();
    const onboardingStartedAt = startedAt.current;
    await (async () => {
      try {
        const result = await writeWelcomeSettings(client, { onboardingStartedAt });
        if (dismissed.current) return;
        if (result.ok) {
          writeWelcomeInProgress(true);
          setStep(identityConfirmed ? "machines" : "identity");
        } else {
          setError(true);
        }
      } catch { if (!dismissed.current) setError(true); }
    })().finally(() => { starting.current = false; if (!dismissed.current) setSaving(false); });
  };
  const finish = async () => {
    if (saving) return;
    setSaving(true); setError(false);
    await (async () => {
      try {
        const result = await writeWelcomeSettings(client, { onboardingCompletedAt: new Date().toISOString() });
        if (dismissed.current) return;
        if (!result.ok) { setError(true); return; }
        writeWelcomeInProgress(false);
        setWelcomeOpen(false);
        setStep("done"); onHome(); onClose();
        requestAnimationFrame(() => document.querySelector<HTMLElement>('[data-testid="composer-editor"]')?.focus());
      } catch { setError(true); }
    })().finally(() => setSaving(false));
  };
  return <WelcomeShell onClose={dismiss} machineName={identity?.machineName ?? null} stage={step === "loading" || step === "error" || step === "greeting" ? 0 : step === "identity" ? 1 : step === "machines" ? 2 : step === "ready" ? 4 : 3}>
    {step === "loading" ? <p role="status">{t("welcome.flow.saving")}</p> : null}
    {step === "error" ? <div role="alert"><p>{t("welcome.flow.saveError")}</p><button type="button" onClick={() => { setStep("loading"); setRetry((n) => n + 1); }}>{t("welcome.flow.retry")}</button></div> : null}
    {step === "greeting" ? <div data-welcome-step="greeting"><p className="welcome-bubble">{t("welcome.flow.greeting")}</p><p>{t("welcome.flow.signInLater")}</p>{error ? <p role="alert">{t("welcome.flow.saveError")}</p> : null}<button type="button" style={primaryButtonStyle} disabled={saving} onClick={() => void start()}>{t(saving ? "welcome.flow.saving" : "welcome.flow.anonymous")}</button></div> : null}
    {step === "identity" && identity ? <OnboardingIdentity identity={identity} mode="first_run" embedded onSave={async (input) => { const result = await save(input); if (result.ok && !dismissed.current) setStep("machines"); return result; }} /> : null}
    {step === "machines" && identity ? <WelcomeMachines tailscale={identity.tailscale} onContinue={() => setStep("providers")} /> : null}
    {step === "providers" ? <WelcomeProviders onContinue={() => setStep("preferences")} /> : null}
    {step === "preferences" ? <WelcomePreferences onContinue={() => replay ? onClose() : setStep("ready")} /> : null}
    {step === "ready" ? <div data-welcome-step="ready"><p className="welcome-bubble">{t("welcome.flow.ready")}</p>{error ? <p role="alert">{t("welcome.flow.saveError")}</p> : null}<button type="button" style={primaryButtonStyle} disabled={saving} onClick={() => void finish()}>{t(saving ? "welcome.flow.saving" : "welcome.flow.start")}</button></div> : null}
  </WelcomeShell>;
}
