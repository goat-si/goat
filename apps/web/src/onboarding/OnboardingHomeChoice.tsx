// First-run onboarding J1: Home machine setup with menu-bar residency ON by default, plus Join path.
import { useId } from "react";
import { useWebT } from "../i18n/index.ts";
import { describedMachineKind } from "../i18n/machine.ts";
import {
  cardSurfaceStyle,
  disabledStyle,
  eyebrowStyle,
  headerMetaRowStyle,
  headerStackStyle,
  headingStyle,
  insetPanelStyle,
  primaryButtonStyle,
  secondaryButtonStyle,
  stepProgressStyle,
  subtitleStyle,
  switchThumbStyle,
  switchTrackStyle,
} from "./onboardingStyles.ts";
import {
  useMenuBarResidencyEnabled,
  writeMenuBarResidencyEnabled,
} from "./residencyStore.ts";

export interface OnboardingHomeChoiceProps {
  /** Optional controlled override; defaults to the shared persistent residencyStore (ON by default). */
  readonly residencyEnabled?: boolean | undefined;
  readonly onResidencyChange?: ((enabled: boolean) => void) | undefined;
  readonly busy?: boolean | undefined;
  readonly stepCurrent?: number | undefined;
  readonly stepTotal?: number | undefined;
  readonly onChooseHome: (residencyEnabled: boolean) => void;
  readonly onChooseJoin: () => void;
}

export function OnboardingHomeChoice({
  residencyEnabled,
  onResidencyChange,
  busy = false,
  stepCurrent,
  stepTotal,
  onChooseHome,
  onChooseJoin,
}: OnboardingHomeChoiceProps) {
  const webT = useWebT();
  // macOS keeps GOAT in the menu bar; Windows and Linux keep it in the system tray.
  const tray = describedMachineKind() !== "mac";
  const storedResidency = useMenuBarResidencyEnabled();
  const effectiveResidency = residencyEnabled ?? storedResidency;
  const residencyLabelId = useId();
  const residencyDescId = useId();

  const toggleResidency = () => {
    if (busy) return;
    const next = !effectiveResidency;
    writeMenuBarResidencyEnabled(next);
    onResidencyChange?.(next);
  };

  return (
    <section
      data-onboarding-surface="true"
      data-onboarding-step="j1"
      aria-label={webT("onboarding.j1.title")}
      style={cardSurfaceStyle}
    >
      <header style={headerStackStyle}>
        <div style={headerMetaRowStyle}>
          <p style={eyebrowStyle}>{webT("onboarding.eyebrow")}</p>
          {stepCurrent !== undefined && stepTotal !== undefined ? (
            <span style={stepProgressStyle}>
              {webT("onboarding.stepProgress", { current: stepCurrent, total: stepTotal })}
            </span>
          ) : null}
        </div>
        <h1 style={headingStyle}>{webT("onboarding.j1.title")}</h1>
        <p style={subtitleStyle}>{webT("onboarding.j1.subtitle")}</p>
      </header>

      <div style={insetPanelStyle}>
        <div
          style={{
            display: "flex",
            alignItems: "flex-start",
            justifyContent: "space-between",
            gap: 14,
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
            <span
              id={residencyLabelId}
              style={{
                fontSize: 13.5,
                lineHeight: "19px",
                fontWeight: 600,
                color: "var(--goat2-ink)",
              }}
            >
              {webT(tray ? "onboarding.j1.residencyLabelTray" : "onboarding.j1.residencyLabel")}
            </span>
            <span
              id={residencyDescId}
              style={{
                fontSize: 12.5,
                lineHeight: "18px",
                color: "var(--goat2-muted)",
              }}
            >
              {webT(tray ? "onboarding.j1.residencyDescriptionTray" : "onboarding.j1.residencyDescription")}
            </span>
          </div>

          <button
            type="button"
            role="switch"
            aria-checked={effectiveResidency}
            aria-labelledby={residencyLabelId}
            aria-describedby={residencyDescId}
            disabled={busy}
            data-onboarding-residency-switch="true"
            onClick={toggleResidency}
            style={switchTrackStyle(effectiveResidency, busy)}
          >
            <span aria-hidden="true" style={switchThumbStyle(effectiveResidency)} />
          </button>
        </div>

        <p
          style={{
            margin: 0,
            paddingTop: 8,
            borderTop: "1px solid var(--goat2-border)",
            fontSize: 12,
            lineHeight: "16px",
            color: "var(--goat2-faint)",
          }}
        >
          {webT("onboarding.j1.residencyFootnote")}
        </p>
      </div>

      <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <button
          type="button"
          data-onboarding-btn="primary"
          data-onboarding-action="choose-home"
          disabled={busy}
          onClick={() => onChooseHome(effectiveResidency)}
          style={{ ...primaryButtonStyle, width: "100%", ...disabledStyle(busy) }}
        >
          {webT("onboarding.j1.homeAction")}
        </button>

        <button
          type="button"
          data-onboarding-btn="secondary"
          data-onboarding-action="choose-join"
          disabled={busy}
          onClick={onChooseJoin}
          style={{ ...secondaryButtonStyle, width: "100%", ...disabledStyle(busy) }}
        >
          {webT("onboarding.j1.joinAction")}
        </button>
      </div>
    </section>
  );
}
