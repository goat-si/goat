import { useEffect, useRef, useState } from "react";
import type { MachineIdentity } from "@goat2/contracts-rs";
import { classifyOnboardingError } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { useCloudAccountStore } from "../auth/cloudAccountClient.ts";
import { OnboardingDiagnosticsBanner } from "../settings/onboarding/OnboardingDiagnosticsBanner.tsx";
import { setWelcomeOpen } from "./identityEditorStore.ts";
import { OnboardingIdentity, type OnboardingIdentitySaveResult } from "./OnboardingIdentity.tsx";
import { WelcomeMachines } from "./WelcomeMachines.tsx";
import { WelcomeProviders } from "./WelcomeProviders.tsx";
import { welcomeStatus } from "./welcomeProviders.logic.ts";
import { useProviderEntries } from "../providers/context.tsx";
import { WelcomePreferences } from "./WelcomePreferences.tsx";
import { WelcomeShell } from "./WelcomeShell.tsx";
import { readWelcomeSettings, writeWelcomeSettings } from "./welcomeSettings.ts";
import { primaryButtonStyle, secondaryButtonStyle } from "./onboardingStyles.ts";

import { WELCOME_IN_PROGRESS_KEY } from "./welcomeProgress.ts";
export { readWelcomeInProgress, WELCOME_IN_PROGRESS_KEY } from "./welcomeProgress.ts";

/** Why a welcome step could not be saved (issue 5619): a cause GOAT can name (a full disk above all) gets its own guidance;
 * anything else keeps the generic line. The step's own button stays the retry (the banner shows no Retry for a full
 * disk, OnboardingDiagnosticsBanner). */
function WelcomeSaveError({ error }: { readonly error: string }) {
  const t = useWebT();
  if (classifyOnboardingError(error, { stage: "settings" }).code === "unknown") return <p role="alert">{t("welcome.flow.saveError")}</p>;
  return <OnboardingDiagnosticsBanner error={error} stage="settings" />;
}
const WELCOME_STEP_KEY = "goat2.welcome.step";
type ResumableStep = "machines" | "providers" | "preferences" | "ready";
const RESUMABLE_STEPS: ReadonlySet<string> = new Set(["machines", "providers", "preferences", "ready"]);

function writeWelcomeInProgress(active: boolean): void {
  try {
    if (active) globalThis.localStorage?.setItem(WELCOME_IN_PROGRESS_KEY, "1");
    else {
      globalThis.localStorage?.removeItem(WELCOME_IN_PROGRESS_KEY);
      globalThis.localStorage?.removeItem(WELCOME_STEP_KEY);
    }
  } catch {
    // Private mode: skip local resume marker.
  }
}

function readSavedWelcomeStep(): ResumableStep | null {
  try {
    const saved = globalThis.localStorage?.getItem(WELCOME_STEP_KEY);
    return saved && RESUMABLE_STEPS.has(saved) ? (saved as ResumableStep) : null;
  } catch {
    return null;
  }
}

function writeSavedWelcomeStep(step: Step): void {
  try {
    if (RESUMABLE_STEPS.has(step)) globalThis.localStorage?.setItem(WELCOME_STEP_KEY, step);
    else globalThis.localStorage?.removeItem(WELCOME_STEP_KEY);
  } catch {
    // Private mode: skip persisted step.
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
  const cloudAccount = useCloudAccountStore(false);
  const signedInAccount = identity?.account === "account" || cloudAccount.data?.authenticated === true;
  const dismiss = () => {
    dismissed.current = true;
    writeWelcomeInProgress(false);
    setWelcomeOpen(false);
    onClose();
  };
  const [step, setStepRaw] = useState<Step>(replay ? "providers" : "loading");
  const setStep = (next: Step) => {
    setStepRaw(next);
    if (!replay) writeSavedWelcomeStep(next);
  };
  const [retry, setRetry] = useState(0);
  const [saving, setSaving] = useState(false);
  // For the guide face only: the name card shows its own progress and error, and the machines card its new machine.
  const [name, setName] = useState<"saving" | "failed" | null>(null);
  const [joined, setJoined] = useState(false);
  const agents = useProviderEntries()?.filter((entry) => welcomeStatus(entry) === "connected").length ?? null;
  const [error, setError] = useState<string | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Track welcome modal visibility for CodeJoinGate and load persisted progress on mount/retry.
  useEffect(() => {
    setWelcomeOpen(true);
    if (replay) return () => { setWelcomeOpen(false); };
    let active = true;
    void readWelcomeSettings(client).then((result) => {
      if (!active || dismissed.current) return;
      if (!result.ok) setStepRaw(result.unsupported ? "unsupported" : "error");
      else if (result.value.onboardingCompletedAt) {
        writeWelcomeInProgress(false);
        setWelcomeOpen(false);
        setStepRaw("done");
        onClose();
      } else if (result.value.onboardingStartedAt && identityConfirmed) {
        const saved = readSavedWelcomeStep();
        setStepRaw(saved && (saved !== "machines" || identity !== null) ? saved : identity !== null ? "machines" : "providers");
      } else if (result.value.onboardingStartedAt) {
        setStepRaw(identity !== null ? "identity" : "providers");
      } else {
        setStepRaw("greeting");
      }
    }, () => { if (active && !dismissed.current) setStepRaw("error"); });
    return () => { active = false; setWelcomeOpen(false); };
  }, [client, replay, retry]);
  if (step === "done") return null;
  if (step === "unsupported") {
    if (!identity) return null;
    return <div data-identity-overlay="" className="welcome-backdrop"><div style={{ margin: "auto", width: "100%", maxWidth: 480 }}><OnboardingIdentity identity={identity} mode="first_run" onCancel={dismiss} onSave={async (input) => { const result = await save(input); if (result.ok && !dismissed.current) { writeWelcomeInProgress(false); onClose(); } return result; }} /></div></div>;
  }
  const start = async () => {
    if (starting.current) return;
    starting.current = true; setSaving(true); setError(null);
    if (startedAt.current === null) startedAt.current = new Date().toISOString();
    const onboardingStartedAt = startedAt.current;
    await (async () => {
      try {
        const result = await writeWelcomeSettings(client, { onboardingStartedAt });
        if (dismissed.current) return;
        if (result.ok) {
          writeWelcomeInProgress(true);
          setStep(identityConfirmed ? (identity ? "machines" : "providers") : identity ? "identity" : "providers");
        } else {
          setError(result.error);
        }
      } catch (failure) { if (!dismissed.current) setError(failure instanceof Error ? failure.message : String(failure)); }
    })().finally(() => { starting.current = false; if (!dismissed.current) setSaving(false); });
  };
  const finish = async () => {
    if (saving) return;
    setSaving(true); setError(null);
    await (async () => {
      try {
        const result = await writeWelcomeSettings(client, { onboardingCompletedAt: new Date().toISOString() });
        if (dismissed.current) return;
        if (!result.ok) { setError(result.error); return; }
        writeWelcomeInProgress(false);
        setWelcomeOpen(false);
        setStepRaw("done"); onHome(); onClose();
        requestAnimationFrame(() => document.querySelector<HTMLElement>('[data-testid="composer-editor"]')?.focus());
      } catch (failure) { setError(failure instanceof Error ? failure.message : String(failure)); }
    })().finally(() => setSaving(false));
  };
  const effectiveStep: Step = (step === "identity" || step === "machines") && !identity ? "providers" : step;
  return <div data-goat2-welcome-popup="" style={{ display: "contents" }}><WelcomeShell onClose={dismiss} saving={saving || name === "saving"} failed={error !== null || name === "failed" || effectiveStep === "error"} machines={Math.max(identity?.machines ?? 1, joined ? 2 : 1)} agents={agents} machineName={identity?.machineName ?? null} stage={effectiveStep === "loading" || effectiveStep === "error" || effectiveStep === "greeting" ? 0 : effectiveStep === "identity" ? 1 : effectiveStep === "machines" ? 2 : effectiveStep === "ready" ? 4 : 3}>
    {effectiveStep === "loading" ? <p role="status">{t("welcome.flow.saving")}</p> : null}
    {effectiveStep === "error" ? <div role="alert" style={{ display: "flex", flexDirection: "column", alignItems: "flex-start", gap: 12 }}><p style={{ margin: 0 }}>{t("welcome.flow.saveError")}</p><button type="button" data-onboarding-btn="secondary" style={secondaryButtonStyle} onClick={() => { setStepRaw("loading"); setRetry((n) => n + 1); }}>{t("welcome.flow.retry")}</button></div> : null}
    {effectiveStep === "greeting" ? (
      <div data-welcome-step="greeting">
        <p className="welcome-bubble">{t("welcome.flow.greeting")}</p>
        <p>{t(signedInAccount ? "welcome.flow.signedInReady" : "welcome.flow.signInLater")}</p>
        {error !== null ? <WelcomeSaveError error={error} /> : null}
        <button type="button" data-onboarding-btn="primary" style={primaryButtonStyle} disabled={saving} onClick={() => void start()}>
          {t(saving ? "welcome.flow.saving" : signedInAccount ? "onboarding.action.continue" : "welcome.flow.anonymous")}
        </button>
      </div>
    ) : null}
    {effectiveStep === "identity" && identity ? <OnboardingIdentity identity={identity} mode="first_run" embedded onSave={async (input) => { setName("saving"); const result = await save(input).catch((failure: unknown) => { setName("failed"); throw failure; }); setName(result.ok ? null : "failed"); if (result.ok && !dismissed.current) setStep("machines"); return result; }} /> : null}
    {effectiveStep === "machines" && identity ? <WelcomeMachines tailscale={identity.tailscale} machines={identity.machines} onJoined={() => setJoined(true)} onContinue={() => setStep("providers")} onBack={!identityConfirmed ? () => setStep("identity") : undefined} /> : null}
    {effectiveStep === "providers" ? <WelcomeProviders onContinue={() => setStep("preferences")} onBack={!replay && identity ? () => setStep("machines") : undefined} /> : null}
    {effectiveStep === "preferences" ? <WelcomePreferences onContinue={() => replay ? onClose() : setStep("ready")} onBack={() => setStep("providers")} /> : null}
    {effectiveStep === "ready" ? <div data-welcome-step="ready"><p className="welcome-bubble">{t("welcome.flow.ready")}</p>{error !== null ? <WelcomeSaveError error={error} /> : null}<div className="welcome-actions"><button type="button" data-onboarding-btn="secondary" style={secondaryButtonStyle} disabled={saving} onClick={() => setStep("preferences")}>{t("onboarding.action.back")}</button><button type="button" data-onboarding-btn="primary" style={primaryButtonStyle} disabled={saving} onClick={() => void finish()}>{t(saving ? "welcome.flow.saving" : "welcome.flow.start")}</button></div></div> : null}
  </WelcomeShell></div>;
}
