// Reusable humanized onboarding & connection error banner for Web Settings & Auth surfaces.
// Classifies raw errors into 9-locale plain-language guidance with collapsible redacted technical
// details and 1-tap Copy Diagnostics (WCAG 2.2 AA contrast, zero raw hex, keyboard accessible).
import { useId, useState, type CSSProperties, type KeyboardEvent } from "react";
import {
  classifyOnboardingError,
  formatOnboardingDiagnostics,
  type OnboardingDiagnosticStage,
  type OnboardingErrorCode,
} from "@goat2/client";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { consumeEscape } from "../../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";

export interface OnboardingDiagnosticsBannerProps {
  readonly error: unknown;
  readonly stage: OnboardingDiagnosticStage;
  /** Optional data-* attribute placed on the primary text element to keep existing DOM test hooks intact. */
  readonly primaryDataAttr?:
    | "data-auth-gate-login-error"
    | "data-auth-gate-handoff-error"
    | "data-auth-gate-invite-error"
    | "data-account-action-error"
    | "data-devices-error"
    | undefined;
  /** Preserve the exact primary message text when callers/tests expect the verbatim host error line. */
  readonly preserveRawMessage?: boolean | undefined;
  readonly onRetry?: (() => void) | undefined;
  readonly onDismiss?: (() => void) | undefined;
  readonly context?: Readonly<Record<string, string | number | boolean | null | undefined>> | undefined;
}

const FONT = 'var(--font-sans, -apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Inter", system-ui, sans-serif)';
const MONO = 'var(--font-mono, "SF Mono", "JetBrains Mono", Menlo, Consolas, monospace)';

const CONTAINER_STYLE: CSSProperties = {
  backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #F7F7F8))",
  border: "1px solid var(--goat2-danger-border, #F2C9C9)",
  borderRadius: "var(--radius-control)",
  display: "flex",
  flexDirection: "column",
  gap: 8,
  padding: "10px 12px",
};

const TITLE_STYLE: CSSProperties = {
  color: "var(--signal-danger-text, var(--goat2-danger, #B42318))",
  fontFamily: FONT,
  fontSize: 13,
  fontWeight: 600,
  lineHeight: "18px",
  margin: 0,
};

const BODY_STYLE: CSSProperties = {
  color: "var(--fg-secondary, var(--goat2-ink, #343438))",
  fontFamily: FONT,
  fontSize: 12,
  fontWeight: 400,
  lineHeight: "17px",
  margin: 0,
};

const ACTIONS_STYLE: CSSProperties = {
  alignItems: "center",
  display: "flex",
  flexWrap: "wrap",
  gap: 8,
};

const BUTTON_STYLE: CSSProperties = {
  alignItems: "center",
  backgroundColor: "var(--surface-bevel-inner, var(--goat2-surface, #FFFFFF))",
  border: "1px solid var(--border-bevel-inner, var(--goat2-border-strong, #DADADA))",
  borderRadius: "var(--radius-mark)",
  color: "var(--fg-primary, var(--goat2-ink, #0F0F10))",
  cursor: "pointer",
  display: "inline-flex",
  fontFamily: FONT,
  fontSize: 12,
  fontWeight: 500,
  gap: 5,
  lineHeight: "16px",
  minHeight: 28,
  padding: "4px 9px",
};

const QUIET_BUTTON_STYLE: CSSProperties = {
  alignItems: "center",
  backgroundColor: "transparent",
  border: "1px solid transparent",
  borderRadius: "var(--radius-mark)",
  color: "var(--fg-muted, var(--goat2-muted, #5C5C62))",
  cursor: "pointer",
  display: "inline-flex",
  fontFamily: FONT,
  fontSize: 12,
  fontWeight: 500,
  gap: 5,
  lineHeight: "16px",
  minHeight: 28,
  padding: "4px 6px",
};

const DETAIL_PRE_STYLE: CSSProperties = {
  backgroundColor: "var(--surface-well, var(--goat2-surface, #FFFFFF))",
  border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  color: "var(--fg-muted, var(--goat2-muted, #5C5C62))",
  fontFamily: MONO,
  fontSize: 12,
  lineHeight: "17px",
  margin: 0,
  maxHeight: 160,
  overflow: "auto",
  padding: "8px 10px",
  whiteSpace: "pre-wrap",
  wordBreak: "break-word",
};

function titleKey(code: OnboardingErrorCode): WebTranslationKey {
  return `onboardingDiag.${code}.title` as WebTranslationKey;
}

function guidanceKey(code: OnboardingErrorCode): WebTranslationKey {
  return `onboardingDiag.${code}.guidance` as WebTranslationKey;
}

export function OnboardingDiagnosticsBanner({
  error,
  stage,
  primaryDataAttr,
  preserveRawMessage = false,
  onRetry,
  onDismiss,
  context,
}: OnboardingDiagnosticsBannerProps) {
  const webT = useWebT();
  const detailId = useId();
  const [expanded, setExpanded] = useState(false);
  const [copyState, setCopyState] = useState<{ readonly error: unknown; readonly status: "idle" | "copied" | "failed" }>({
    error,
    status: "idle",
  });
  const copyStatus = copyState.error === error ? copyState.status : "idle";

  const deviceOnline = typeof navigator !== "undefined" && typeof navigator.onLine === "boolean"
    ? navigator.onLine
    : undefined;
  const classified = classifyOnboardingError(error, { deviceOnline, stage });
  const title = webT(titleKey(classified.code));
  const guidance = webT(guidanceKey(classified.code));
  const primaryText =
    preserveRawMessage || classified.code === "unknown"
      ? (classified.redactedDetail || title)
      : title;
  const showSubtitle =
    preserveRawMessage || classified.code === "unknown"
      ? (classified.code === "unknown" ? guidance : `${title}: ${guidance}`)
      : guidance;

  const handleCopy = () => {
    const payload = formatOnboardingDiagnostics({
      error,
      surface: "web",
      stage,
      deviceOnline,
      context,
    });
    const clipboard = typeof navigator !== "undefined" ? navigator.clipboard : undefined;
    if (!clipboard || typeof clipboard.writeText !== "function") {
      setCopyState({ error, status: "failed" });
      return;
    }
    void clipboard.writeText(payload).then(
      () => setCopyState({ error, status: "copied" }),
      () => setCopyState({ error, status: "failed" }),
    );
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "Escape" || isImeComposingEvent(event)) return;
    if (expanded) {
      consumeEscape(event);
      setExpanded(false);
    } else if (onDismiss) {
      consumeEscape(event);
      onDismiss();
    }
  };

  const primaryAttrProp = primaryDataAttr ? { [primaryDataAttr]: "" } : {};

  const ownsEscape = expanded || Boolean(onDismiss);

  return (
    <div
      data-onboarding-diagnostics-banner={classified.code}
      data-settings-escape-owner={ownsEscape ? "true" : undefined}
      onKeyDown={handleKeyDown}
      style={CONTAINER_STYLE}
    >
      <p role="alert" {...primaryAttrProp} style={TITLE_STYLE}>
        {primaryText}
      </p>
      <p style={BODY_STYLE}>{showSubtitle}</p>

      <div style={ACTIONS_STYLE}>
        {onRetry && classified.retryable ? (
          <button type="button" data-onboarding-diag-retry="" onClick={onRetry} style={BUTTON_STYLE}>
            {webT("onboardingDiag.retry")}
          </button>
        ) : null}

        <button
          type="button"
          data-onboarding-diag-copy=""
          onClick={handleCopy}
          style={BUTTON_STYLE}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
            <rect x="9" y="9" width="11" height="11" rx="2" fill="none" stroke="currentColor" strokeWidth="1.75" />
            <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" />
          </svg>
          <span>{webT("onboardingDiag.copyDiagnostics")}</span>
        </button>

        {classified.redactedDetail ? (
          <button
            type="button"
            data-onboarding-diag-toggle=""
            aria-expanded={expanded}
            aria-controls={detailId}
            onClick={() => setExpanded((prev) => !prev)}
            style={QUIET_BUTTON_STYLE}
          >
            {webT(expanded ? "onboardingDiag.hideTechnicalDetails" : "onboardingDiag.technicalDetails")}
          </button>
        ) : null}

        {onDismiss ? (
          <button
            type="button"
            data-onboarding-diag-dismiss=""
            onClick={onDismiss}
            style={QUIET_BUTTON_STYLE}
          >
            {webT("onboardingDiag.dismiss")}
          </button>
        ) : null}

        {copyStatus !== "idle" ? (
          <span
            role="status"
            aria-live="polite"
            data-onboarding-diag-copy-status={copyStatus}
            style={{
              ...BODY_STYLE,
              color:
                copyStatus === "failed"
                  ? "var(--signal-danger-text, var(--goat2-danger, #B42318))"
                  : "var(--fg-muted, var(--goat2-muted, #5C5C62))",
            }}
          >
            {webT(copyStatus === "copied" ? "onboardingDiag.copied" : "onboardingDiag.copyFailed")}
          </span>
        ) : null}
      </div>

      {expanded && classified.redactedDetail ? (
        <pre id={detailId} data-onboarding-diag-details="" style={DETAIL_PRE_STYLE}>
          {classified.redactedDetail}
        </pre>
      ) : null}
    </div>
  );
}
