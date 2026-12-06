// M6 Mobile (<768px) Smart Native App Handoff Banner — Recessed Precision / Layered Neutral (#364 §3, #443).
import type { CSSProperties } from "react";
import "../auth/recessedOnboarding.css";
import { GoatEmblem } from "../auth/CloudAuthGate.tsx";
import { useWebT } from "../i18n/index.ts";
import { ExternalLinkIcon } from "../v1/components/solar/index.tsx";
import { buildNativeAppDeepLink, enterMobileLiteMode } from "./hostedRuntime.ts";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--onb-fg-primary)";
const MUTED = "var(--onb-fg-muted)";
const WELL = "var(--onb-well)";

const INSTALL_URL = "https://trygoat.ai/download";

const ACTION_BASE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 8,
  width: "100%",
  minHeight: 46,
  padding: "10px 16px",
  fontFamily: FONT,
  fontSize: 14,
  fontWeight: 500,
  textDecoration: "none",
  cursor: "pointer",
  boxSizing: "border-box",
};

export function MobileHandoffBanner({
  activeNodeId,
  onContinueLite,
  onOpenNativeApp,
}: {
  readonly activeNodeId: string | null;
  readonly onContinueLite?: () => void;
  readonly onOpenNativeApp?: (href: string) => void;
}) {
  const tr = useWebT();
  const deepLink = buildNativeAppDeepLink(activeNodeId);

  return (
    <main
      data-hosted-mobile-handoff=""
      aria-labelledby="hosted-mobile-handoff-title"
      style={{
        minHeight: "100dvh",
        width: "100%",
        boxSizing: "border-box",
        backgroundColor: WELL,
        color: INK,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        padding:
          "calc(28px + env(safe-area-inset-top, 0px)) 20px calc(28px + env(safe-area-inset-bottom, 0px))",
        fontFamily: FONT,
      }}
    >
      <section
        className="goat2-onb-card"
        style={{
          width: "100%",
          maxWidth: 420,
          padding: 24,
          display: "flex",
          flexDirection: "column",
          gap: 20,
          boxSizing: "border-box",
        }}
      >
        <GoatEmblem size={30} />

        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <h1
            id="hosted-mobile-handoff-title"
            className="goat2-onb-heading"
            style={{
              margin: 0,
              fontSize: 20,
              lineHeight: "26px",
              fontWeight: 600,
              letterSpacing: "-0.015em",
              color: INK,
            }}
          >
            {tr("hosted.mobileHandoffTitle")}
          </h1>
          <p className="goat2-onb-copy" style={{ margin: 0, fontSize: 13.5, lineHeight: 1.55, color: MUTED }}>
            {tr("hosted.mobileHandoffBody")}
          </p>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <a
            href={deepLink}
            className="goat2-onb-btn-primary"
            data-hosted-handoff-open-app=""
            onClick={(e) => {
              if (onOpenNativeApp) {
                e.preventDefault();
                onOpenNativeApp(deepLink);
              }
            }}
            style={ACTION_BASE}
          >
            <ExternalLinkIcon size={15} />
            <span>{tr("hosted.openNativeApp")}</span>
          </a>

          <a
            href={INSTALL_URL}
            target="_blank"
            rel="noopener noreferrer"
            className="goat2-onb-btn-secondary"
            data-hosted-handoff-install=""
            style={ACTION_BASE}
          >
            <span>{tr("hosted.installGoat2")}</span>
          </a>

          <button
            type="button"
            className="goat2-onb-btn-quiet"
            data-hosted-handoff-continue-lite=""
            onClick={() => (onContinueLite ? onContinueLite() : enterMobileLiteMode())}
            style={ACTION_BASE}
          >
            <span>{tr("hosted.continueLiteMobile")}</span>
          </button>
        </div>

        <p className="goat2-onb-copy" style={{ margin: 0, fontSize: 12, lineHeight: "18px", color: MUTED }}>
          {tr("hosted.mobileHandoffFootnote")}
        </p>
      </section>
    </main>
  );
}
