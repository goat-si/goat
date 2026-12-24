// Calm bottom-right offer banner for one-time Dev-to-Nightly/Release settings import (N10).
import { useState, type CSSProperties } from "react";
import { useClient } from "../host/HostProvider.tsx";
import {
  dismissDevImportOffer,
  formatDevImportSummary,
  runImportFromDev,
  useDevImportStatus,
} from "../host/devImport.ts";
import type { DevImportReport } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import {
  disabledStyle,
  dockCardStyle,
  dockHeadingStyle,
  eyebrowStyle,
  headerStackStyle,
  insetPanelStyle,
  primaryButtonStyle,
  secondaryButtonStyle,
  subtitleStyle,
} from "./onboardingStyles.ts";

const bannerStyle: CSSProperties = {
  ...dockCardStyle,
  position: "fixed",
  right: 16,
  bottom: 16,
  zIndex: 45,
  maxWidth: "min(420px, calc(100vw - 32px))",
  maxHeight: "calc(100dvh - 32px)",
  overflowY: "auto",
};

const errorBoxStyle: CSSProperties = {
  margin: 0,
  fontSize: 12.5,
  lineHeight: "18px",
  color: "var(--goat2-danger-text)",
  border: "1px solid var(--goat2-danger-border)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  paddingBlock: 8,
  paddingInline: 10,
  backgroundColor: "var(--goat2-surface-subtle)",
};

const summaryListStyle: CSSProperties = {
  listStyle: "none",
  margin: 0,
  padding: 0,
  display: "flex",
  flexDirection: "column",
  gap: 8,
};

const summaryRowStyle: CSSProperties = {
  display: "flex",
  alignItems: "baseline",
  justifyContent: "space-between",
  gap: 12,
  fontSize: 13,
  lineHeight: "18px",
};

const summaryNoteStyle: CSSProperties = {
  margin: 0,
  fontSize: 12,
  lineHeight: "17px",
  color: "var(--goat2-muted)",
};

export function DevImportOfferBanner() {
  const client = useClient();
  const status = useDevImportStatus(client);
  const webT = useWebT();
  const [busy, setBusy] = useState<"import" | "dismiss" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [completedReport, setCompletedReport] = useState<DevImportReport | null>(null);

  const shouldShow =
    status?.offerPrompt === true || busy !== null || completedReport !== null || error !== null;
  if (!shouldShow) return null;

  const isBusy = busy !== null;

  const handleImport = async () => {
    if (isBusy) return;
    setBusy("import");
    setError(null);
    await (async () => {
      try {
        const outcome = await runImportFromDev(client);
        if (outcome.ok) {
          setCompletedReport(outcome.report);
        } else {
          setError(outcome.message);
        }
      } catch (err) {
        setError(err instanceof Error ? err.message : webT("devImport.importErrorFallback"));
      }
    })().finally(() => setBusy(null));
  };

  const handleDismiss = async () => {
    if (isBusy) return;
    setBusy("dismiss");
    setError(null);
    await (async () => {
      try {
        const outcome = await dismissDevImportOffer(client);
        if (!outcome.ok) {
          setError(outcome.message);
        }
      } catch (err) {
        setError(err instanceof Error ? err.message : webT("devImport.dismissErrorFallback"));
      }
    })().finally(() => setBusy(null));
  };

  const handleDone = () => {
    setCompletedReport(null);
    setError(null);
  };

  if (completedReport !== null) {
    const items = formatDevImportSummary(completedReport, webT);
    return (
      <section
        role="region"
        data-onboarding-surface="true"
        data-dev-import-banner=""
        aria-label={webT("devImport.summaryHeading")}
        style={bannerStyle}
      >
        <header style={headerStackStyle}>
          <p style={eyebrowStyle}>{webT("devImport.eyebrow")}</p>
          <h2 style={dockHeadingStyle}>{webT("devImport.summaryHeading")}</h2>
        </header>

        <div data-dev-import-summary="" style={insetPanelStyle}>
          <ul style={summaryListStyle}>
            {items.map((item) => (
              <li key={item.id} data-dev-import-item={item.id} style={summaryRowStyle}>
                <span style={{ color: "var(--goat2-ink)", fontWeight: 500 }}>{item.label}</span>
                <span
                  style={{
                    color: item.status === "imported" ? "var(--goat2-ink)" : "var(--goat2-muted)",
                    textAlign: "right",
                    fontVariantNumeric: "tabular-nums",
                  }}
                >
                  {item.detail}
                </span>
              </li>
            ))}
          </ul>
          <p style={summaryNoteStyle}>{webT("devImport.summaryNote")}</p>
        </div>

        <button
          type="button"
          data-onboarding-btn="primary"
          data-dev-import-action="done"
          onClick={handleDone}
          style={{ ...primaryButtonStyle, width: "100%" }}
        >
          {webT("devImport.done")}
        </button>
      </section>
    );
  }

  return (
    <section
      role="region"
      data-onboarding-surface="true"
      data-dev-import-banner=""
      aria-label={webT("devImport.action")}
      aria-busy={isBusy}
      style={bannerStyle}
    >
      <header style={headerStackStyle}>
        <p style={eyebrowStyle}>{webT("devImport.eyebrow")}</p>
        <h2 style={dockHeadingStyle}>{webT("devImport.action")}</h2>
        <p style={subtitleStyle}>{webT("devImport.bannerDescription")}</p>
      </header>

      {error ? (
        <p role="alert" style={errorBoxStyle}>
          <HostErrorText message={error} />
        </p>
      ) : null}

      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <button
          type="button"
          data-onboarding-btn="primary"
          data-dev-import-action="import"
          disabled={isBusy}
          onClick={() => void handleImport()}
          style={{ ...primaryButtonStyle, width: "100%", ...disabledStyle(isBusy) }}
        >
          {busy === "import" ? webT("devImport.importing") : webT("devImport.action")}
        </button>

        <button
          type="button"
          data-onboarding-btn="secondary"
          data-dev-import-action="dismiss"
          disabled={isBusy}
          onClick={() => void handleDismiss()}
          style={{ ...secondaryButtonStyle, width: "100%", ...disabledStyle(isBusy) }}
        >
          {webT("devImport.notNow")}
        </button>
      </div>
    </section>
  );
}
