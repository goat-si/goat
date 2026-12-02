// First-run onboarding J5: Home-off stateful dock prompt with retry, Home failover, and offline continuation.
import { useWebT } from "../i18n/index.ts";
import {
  disabledStyle,
  dockCardStyle,
  dockHeadingStyle,
  eyebrowStyle,
  ghostButtonStyle,
  headerStackStyle,
  insetPanelStyle,
  primaryButtonStyle,
  secondaryButtonStyle,
  subtitleStyle,
} from "./onboardingStyles.ts";

export interface HomeOfflineDockPromptProps {
  readonly homeName: string;
  readonly lastSeenLabel?: string | null | undefined;
  readonly checking?: boolean | undefined;
  readonly onRetry: () => void;
  readonly onPromoteToHome: () => void;
  readonly onContinueOffline?: (() => void) | undefined;
}

export function HomeOfflineDockPrompt({
  homeName,
  lastSeenLabel = null,
  checking = false,
  onRetry,
  onPromoteToHome,
  onContinueOffline,
}: HomeOfflineDockPromptProps) {
  const webT = useWebT();

  return (
    <section
      role="region"
      data-onboarding-surface="true"
      data-onboarding-step="j5"
      aria-label={webT("onboarding.j5.eyebrow")}
      aria-busy={checking}
      style={dockCardStyle}
    >
      <header style={headerStackStyle}>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <span
            aria-hidden="true"
            style={{
              width: 8,
              height: 8,
              borderRadius: 999,
              backgroundColor: "var(--goat2-status-warn)",
              flexShrink: 0,
            }}
          />
          <p style={eyebrowStyle}>{webT("onboarding.j5.eyebrow")}</p>
        </div>

        <h2 style={dockHeadingStyle}>
          {webT("onboarding.j5.title", { homeName })}
        </h2>
        <p style={subtitleStyle}>{webT("onboarding.j5.subtitle")}</p>
      </header>

      <div style={insetPanelStyle}>
        {lastSeenLabel ? (
          <p
            data-home-offline-last-seen="true"
            style={{
              margin: 0,
              fontSize: 12,
              lineHeight: "16px",
              fontWeight: 550,
              color: "var(--goat2-ink)",
            }}
          >
            {webT("onboarding.j5.lastSeen", { time: lastSeenLabel })}
          </p>
        ) : null}

        <p
          style={{
            margin: 0,
            fontSize: 12.5,
            lineHeight: "18px",
            color: "var(--goat2-muted)",
          }}
        >
          {webT("onboarding.j5.wakeHint", { homeName })}
        </p>
      </div>

      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <button
          type="button"
          data-onboarding-btn="primary"
          data-home-offline-action="retry"
          disabled={checking}
          onClick={onRetry}
          style={{ ...primaryButtonStyle, width: "100%", ...disabledStyle(checking) }}
        >
          {checking
            ? webT("onboarding.j5.checkingAction")
            : webT("onboarding.j5.retryAction")}
        </button>

        <button
          type="button"
          data-onboarding-btn="secondary"
          data-home-offline-action="promote"
          disabled={checking}
          onClick={onPromoteToHome}
          style={{ ...secondaryButtonStyle, width: "100%", ...disabledStyle(checking) }}
        >
          {webT("onboarding.j5.promoteAction")}
        </button>

        {onContinueOffline ? (
          <button
            type="button"
            data-onboarding-btn="ghost"
            data-home-offline-action="continue-offline"
            disabled={checking}
            onClick={onContinueOffline}
            style={{ ...ghostButtonStyle, width: "100%", ...disabledStyle(checking) }}
          >
            {webT("onboarding.j5.localOnlyAction")}
          </button>
        ) : null}
      </div>
    </section>
  );
}
