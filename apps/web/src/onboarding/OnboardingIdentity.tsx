// Part 10 first run J0 (PRD part10 identity.md "첫 실행", "세 가지 이름"): the owner's name (Pen's signed owner record,
// shared by every machine) and this machine's name (its Pen name, the SSH alias pen-<name>). Sign-in needs the GOAT
// cloud service, which does not run yet, so the screen says what is true today: no account, Tailscale only. A machine
// name many machines share (an image hostname like Cursor Cloud's "cursor", or another tailnet device's name) is
// never kept by a plain Continue: the person changes it or keeps it on purpose.
import { useId, useState, type FormEvent } from "react";
import type { MachineIdentity } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { TriangleAlertIcon } from "../solarEntry.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import {
  SANS_FONT,
  cardSurfaceStyle,
  disabledStyle,
  eyebrowStyle,
  headerStackStyle,
  headingStyle,
  insetPanelStyle,
  primaryButtonStyle,
  secondaryButtonStyle,
  subtitleStyle,
  textInputStyle,
} from "./onboardingStyles.ts";
import { derivePenMachineSlug, isValidPenMachineName } from "./machineSlug.ts";
// Pen's owner-name rule: 1 to 64 characters, not blank, no control or format characters.
const OWNER_FORBIDDEN = /[\u0000-\u001f\u007f-\u009f\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff]/;
const OWNER_MAX_LENGTH = 64;

export function validOwnerName(name: string): boolean {
  const trimmed = name.trim();
  const length = [...trimmed].length;
  return length >= 1 && length <= OWNER_MAX_LENGTH && !OWNER_FORBIDDEN.test(trimmed);
}

export function validMachineName(name: string): boolean {
  return isValidPenMachineName(name);
}

export type OnboardingIdentitySaveResult = { readonly ok: true } | { readonly ok: false; readonly message: string };

export interface OnboardingIdentityProps {
  readonly identity: MachineIdentity;
  /** first_run: shown until confirmed; edit: opened from the account menu or Settings › Account. */
  readonly mode: "first_run" | "edit";
  readonly onSave: (input: { readonly ownerName: string; readonly machineName: string }) => Promise<OnboardingIdentitySaveResult>;
  readonly onCancel?: (() => void) | undefined;
  readonly embedded?: boolean | undefined;
}

function initialMachineName(identity: MachineIdentity): string {
  if (identity.sharedName && identity.suggestedMachineName) return identity.suggestedMachineName;
  return identity.machineName ?? "";
}

const labelStyle = { fontSize: 13, fontWeight: 600, color: "var(--goat2-ink)" } as const;
const hintStyle = { margin: 0, fontSize: 12, lineHeight: "17px", color: "var(--goat2-muted)" } as const;
const fieldStyle = { display: "flex", flexDirection: "column", gap: 6 } as const;
const warnStyle = {
  margin: 0,
  fontSize: 12.5,
  lineHeight: "18px",
  color: "var(--goat2-ink)",
  backgroundColor: "var(--goat2-surface-subtle)",
  border: "1px solid var(--goat2-border)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  padding: "8px 10px",
  display: "flex",
  gap: 8,
  alignItems: "flex-start",
} as const;
const errorStyle = { margin: 0, fontSize: 12.5, lineHeight: "18px", color: "var(--goat2-danger-text)" } as const;

export function OnboardingIdentity({ identity, mode, onSave, onCancel, embedded = false }: OnboardingIdentityProps) {
  const webT = useWebT();
  // The dialog gives the focus back to what had it before, when it goes away.
  const [returnFocusOnClose] = useState(() => {
    const previous = document.activeElement as HTMLElement | null;
    return (dialog: HTMLElement | null) => (dialog ? () => previous?.focus() : undefined);
  });
  const titleId = useId();
  const ownerId = useId();
  const ownerHintId = useId();
  const machineId = useId();
  const machineHintId = useId();
  const [ownerName, setOwnerName] = useState(identity.ownerName ?? identity.suggestedOwnerName ?? "");
  const [machineName, setMachineName] = useState(initialMachineName(identity));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Issue 5660: the Return that ends a Korean (CJK) composition in a name field never submits the form.
  const imeForm = useImeSafeFormProps();

  const ownerOk = validOwnerName(ownerName);
  const ownerTooLong = [...ownerName.trim()].length > OWNER_MAX_LENGTH;
  const machineOk = validMachineName(machineName);
  const suggestedSlug = !machineOk ? derivePenMachineSlug(machineName) : null;
  const keepsSharedName = identity.sharedName != null && machineName === identity.machineName;
  const canSave = ownerOk && machineOk && !saving;
  const primaryLabel = saving
    ? webT("onboarding.j0.saving")
    : keepsSharedName
      ? webT("onboarding.j0.keepShared", { name: machineName })
      : mode === "first_run"
        ? webT("onboarding.j0.continue")
        : webT("onboarding.j0.save");

  const submit = async (event?: FormEvent) => {
    event?.preventDefault();
    if (!canSave) return;
    setSaving(true);
    setError(null);
    let result: OnboardingIdentitySaveResult | null = null;
    try {
      result = await onSave({ ownerName: ownerName.trim(), machineName });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSaving(false);
    if (result !== null && !result.ok) setError(result.message);
  };

  const tailscaleLine =
    identity.tailscale === "running"
      ? webT("onboarding.j0.tailscaleRunning")
      : identity.tailscale === "stopped"
        ? webT("onboarding.j0.tailscaleStopped")
        : webT("onboarding.j0.tailscaleMissing");

  return (
    <section
      ref={embedded ? undefined : returnFocusOnClose}
      onKeyDown={(event) => {
        if (!embedded && onCancel && event.key === "Escape" && !isImeComposingEvent(event) && !event.defaultPrevented && (event.target as HTMLElement).closest('[role="dialog"]') === event.currentTarget) { event.preventDefault(); event.stopPropagation(); onCancel(); }
      }}
      role={embedded ? undefined : "dialog"}
      aria-modal={embedded ? undefined : "true"}
      aria-labelledby={titleId}
      data-onboarding-surface="true"
      data-onboarding-step="j0"
      data-onboarding-mode={mode}
      style={embedded ? { display: "flex", flexDirection: "column", gap: 16 } : { ...cardSurfaceStyle, position: "relative" }}
    >
      {!embedded && onCancel ? <button type="button" className="welcome-close" aria-label={webT("settings.projects.close")} onClick={onCancel}>×</button> : null}
      {embedded ? <p id={titleId} className="welcome-bubble">{webT("welcome.flow.identityQuestion")}</p> : <header style={headerStackStyle}>
        <p style={eyebrowStyle}>{webT(mode === "first_run" ? "onboarding.j0.eyebrow" : "onboarding.j0.editEyebrow")}</p>
        <h1 id={titleId} style={headingStyle}>{webT(mode === "first_run" ? "onboarding.j0.title" : "onboarding.j0.editTitle")}</h1>
        {mode === "first_run" ? <p style={subtitleStyle}>{webT("onboarding.j0.subtitle")}</p> : null}
      </header>}

      <form {...imeForm} onSubmit={(e) => void submit(e)} style={{ display: "flex", flexDirection: "column", gap: 16 }} noValidate>
        <div style={fieldStyle}>
          <label htmlFor={ownerId} style={labelStyle}>{webT("onboarding.j0.ownerLabel")}</label>
          <input
            id={ownerId}
            data-identity-owner=""
            autoFocus
            autoComplete="name"
            maxLength={128}
            value={ownerName}
            onChange={(e) => setOwnerName(e.currentTarget.value)}
            aria-invalid={!ownerOk || undefined}
            aria-describedby={ownerHintId}
            style={{ ...textInputStyle, fontFamily: SANS_FONT, fontSize: 13.5 }}
          />
          <p id={ownerHintId} aria-live="polite" style={ownerTooLong ? errorStyle : hintStyle}>
            {ownerTooLong
              ? webT("onboarding.j0.ownerTooLong", { count: OWNER_MAX_LENGTH })
              : webT("onboarding.j0.ownerHint")}
          </p>
        </div>

        <div style={fieldStyle}>
          <label htmlFor={machineId} style={labelStyle}>{webT("onboarding.j0.machineLabel")}</label>
          <input
            id={machineId}
            data-identity-machine=""
            autoComplete="off"
            autoCapitalize="none"
            spellCheck={false}
            maxLength={64}
            value={machineName}
            onChange={(e) => setMachineName(e.currentTarget.value)}
            aria-invalid={!machineOk || undefined}
            aria-describedby={machineHintId}
            style={{ ...textInputStyle, fontFamily: "var(--font-mono, ui-monospace, monospace)" }}
          />
          <p id={machineHintId} style={hintStyle}>
            {machineOk
              ? webT("onboarding.j0.machineHint", { name: machineName })
              : webT("onboarding.j0.machineInvalid")}
          </p>
          {suggestedSlug !== null ? (
            <div data-identity-machine-slug-suggestion="" style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <span style={hintStyle}>{webT("onboarding.j0.machineAsciiSuggestion", { slug: suggestedSlug })}</span>
              <button
                type="button"
                data-identity-use-slug=""
                onClick={() => setMachineName(suggestedSlug)}
                style={{ ...secondaryButtonStyle, height: 26, padding: "0 10px", fontSize: 12 }}
              >
                {webT("onboarding.j0.machineUseSlug", { slug: suggestedSlug })}
              </button>
            </div>
          ) : null}
          {keepsSharedName ? (
            <p data-identity-shared-name={identity.sharedName ?? ""} style={warnStyle}>
              <TriangleAlertIcon aria-hidden="true" size={14} style={{ color: "var(--goat2-status-warn)", flexShrink: 0, marginTop: 2 }} />
              <span>
                {identity.sharedName === "tailnet_duplicate"
                  ? webT("onboarding.j0.sharedTailnet", { name: machineName })
                  : webT("onboarding.j0.sharedImage", { name: machineName })}
              </span>
            </p>
          ) : null}
        </div>

        {!embedded ? <div data-identity-account={identity.account} style={insetPanelStyle}>
          <p style={{ margin: 0, fontSize: 13, fontWeight: 600, color: "var(--goat2-ink)" }}>
            {identity.account === "anonymous" ? webT("onboarding.j0.accountTitle") : webT("onboarding.j0.accountBound")}
          </p>
          {identity.account === "anonymous" ? <p style={hintStyle}>{webT("onboarding.j0.accountBody")}</p> : null}
          <p data-identity-tailscale={identity.tailscale} style={hintStyle}>{tailscaleLine}</p>
        </div> : null}

        {error !== null ? <p role="alert" style={errorStyle}><HostErrorText message={error} /></p> : null}

        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
          {onCancel ? (
            <button type="button" onClick={onCancel} disabled={saving} style={{ ...secondaryButtonStyle, ...disabledStyle(saving) }}>
              {webT("onboarding.j0.cancel")}
            </button>
          ) : null}
          <button type="submit" disabled={!canSave} style={{ ...primaryButtonStyle, ...disabledStyle(!canSave) }}>
            {primaryLabel}
          </button>
        </div>
      </form>
    </section>
  );
}
