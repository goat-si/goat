// First-run onboarding J3: 6-digit SAS verification confirmation step before establishing trust.
import { useId } from "react";
import { useWebT } from "../i18n/index.ts";
import {
  cardSurfaceStyle,
  dangerButtonStyle,
  disabledStyle,
  eyebrowStyle,
  formatSasCode,
  ghostButtonStyle,
  headerMetaRowStyle,
  headerStackStyle,
  headingStyle,
  primaryButtonStyle,
  sasCodeTextStyle,
  sasPlateStyle,
  stepProgressStyle,
  subtitleStyle,
} from "./onboardingStyles.ts";

export interface OnboardingSasVerifyProps {
  readonly peerName: string;
  readonly sasCode: string;
  readonly busy?: boolean | undefined;
  readonly stepCurrent?: number | undefined;
  readonly stepTotal?: number | undefined;
  readonly onConfirm: () => void;
  readonly onMismatch: () => void;
  readonly onBack?: (() => void) | undefined;
  /** Shown instead of the mismatch warning while the join waits on the other machine. */
  readonly notice?: string | null | undefined;
  /** Ends a join that is waiting on the other machine; stays usable while busy. */
  readonly onCancel?: (() => void) | undefined;
}

export function OnboardingSasVerify({
  peerName,
  sasCode,
  busy = false,
  stepCurrent,
  stepTotal,
  onConfirm,
  onMismatch,
  onBack,
  notice = null,
  onCancel,
}: OnboardingSasVerifyProps) {
  const webT = useWebT();
  const codeLabelId = useId();
  const formattedCode = formatSasCode(sasCode);

  return (
    <section
      data-onboarding-surface="true"
      data-onboarding-step="j3"
      aria-label={webT("onboarding.j3.title")}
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
        <h1 style={headingStyle}>{webT("onboarding.j3.title")}</h1>
        <p style={subtitleStyle}>{webT("onboarding.j3.subtitle", { peerName })}</p>
      </header>

      <div
        role="group"
        aria-labelledby={codeLabelId}
        data-onboarding-sas-plate="true"
        style={sasPlateStyle}
      >
        <span
          id={codeLabelId}
          style={{
            fontSize: 12,
            lineHeight: "16px",
            fontWeight: 550,
            color: "var(--goat2-muted)",
          }}
        >
          {webT("onboarding.j3.codeLabel")}
        </span>
        <output data-onboarding-sas-code="true" style={sasCodeTextStyle}>
          {formattedCode}
        </output>
        <span
          style={{
            fontSize: 12,
            lineHeight: "16px",
            color: "var(--goat2-faint)",
          }}
        >
          {webT("onboarding.j3.peerLabel", { peerName })}
        </span>
      </div>

      <p
        role={notice ? "status" : undefined}
        data-onboarding-sas-notice={notice ? "true" : undefined}
        style={{
          margin: 0,
          fontSize: 12.5,
          lineHeight: "18px",
          color: "var(--goat2-muted)",
        }}
      >
        {notice ?? webT("onboarding.j3.mismatchWarning")}
      </p>

      <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <button
          type="button"
          data-onboarding-btn="primary"
          data-onboarding-action="sas-confirm"
          disabled={busy}
          onClick={onConfirm}
          style={{ ...primaryButtonStyle, width: "100%", ...disabledStyle(busy) }}
        >
          {webT("onboarding.j3.confirmAction")}
        </button>

        <button
          type="button"
          data-onboarding-btn="danger"
          data-onboarding-action="sas-mismatch"
          disabled={busy}
          onClick={onMismatch}
          style={{ ...dangerButtonStyle, width: "100%", ...disabledStyle(busy) }}
        >
          {webT("onboarding.j3.mismatchAction")}
        </button>

        {onCancel ? (
          <button
            type="button"
            data-onboarding-btn="ghost"
            data-onboarding-action="sas-cancel"
            onClick={onCancel}
            style={{ ...ghostButtonStyle, width: "100%" }}
          >
            {webT("onboarding.j0.cancel")}
          </button>
        ) : null}
      </div>

      {onBack ? (
        <div
          style={{
            display: "flex",
            justifyContent: "flex-start",
            paddingTop: 4,
            borderTop: "1px solid var(--goat2-border)",
          }}
        >
          <button
            type="button"
            data-onboarding-btn="ghost"
            data-onboarding-action="back"
            disabled={busy}
            onClick={onBack}
            style={{ ...ghostButtonStyle, ...disabledStyle(busy) }}
          >
            {webT("onboarding.action.back")}
          </button>
        </div>
      ) : null}
    </section>
  );
}
