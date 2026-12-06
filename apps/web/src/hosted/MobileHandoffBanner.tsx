// M6 Mobile (<768px) Smart Native App Handoff Banner with >=44px touch targets (#364 §3).
import type { CSSProperties } from "react";
import { useWebT } from "../i18n/index.ts";
import { ExternalLinkIcon, SmartphoneIcon } from "../v1/components/solar/index.tsx";
import { buildNativeAppDeepLink, enterMobileLiteMode } from "./hostedRuntime.ts";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const BORDER = "var(--goat2-border, #ECECEC)";
const INPUT_BORDER = "var(--goat2-input-border, #DFDFDF)";
const SURFACE = "var(--goat2-surface, #FFFFFF)";
const SURFACE_SUBTLE = "var(--goat2-surface-subtle, #FAFAFA)";

const INSTALL_URL = "https://trygoat.ai/download";

const ACTION_BASE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 8,
  width: "100%",
  minHeight: 46,
  padding: "10px 16px",
  borderRadius: 10,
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
        backgroundColor: SURFACE,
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
        style={{
          width: "100%",
          maxWidth: 420,
          display: "flex",
          flexDirection: "column",
          gap: 20,
        }}
      >
        <div
          aria-hidden="true"
          style={{
            width: 48,
            height: 48,
            borderRadius: 12,
            border: `1px solid ${BORDER}`,
            backgroundColor: SURFACE_SUBTLE,
            color: INK,
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <SmartphoneIcon size={22} />
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <h1
            id="hosted-mobile-handoff-title"
            style={{
              margin: 0,
              fontSize: 22,
              lineHeight: "28px",
              fontWeight: 600,
              letterSpacing: "-0.02em",
              color: INK,
            }}
          >
            {tr("hosted.mobileHandoffTitle")}
          </h1>
          <p style={{ margin: 0, fontSize: 14, lineHeight: "21px", color: MUTED }}>
            {tr("hosted.mobileHandoffBody")}
          </p>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <a
            href={deepLink}
            data-hosted-handoff-open-app=""
            onClick={(e) => {
              if (onOpenNativeApp) {
                e.preventDefault();
                onOpenNativeApp(deepLink);
              }
            }}
            style={{
              ...ACTION_BASE,
              border: `1px solid ${INK}`,
              backgroundColor: INK,
              color: SURFACE,
            }}
          >
            <ExternalLinkIcon size={15} />
            <span>{tr("hosted.openNativeApp")}</span>
          </a>

          <a
            href={INSTALL_URL}
            target="_blank"
            rel="noopener noreferrer"
            data-hosted-handoff-install=""
            style={{
              ...ACTION_BASE,
              border: `1px solid ${INPUT_BORDER}`,
              backgroundColor: SURFACE,
              color: INK,
            }}
          >
            <span>{tr("hosted.installGoat2")}</span>
          </a>

          <button
            type="button"
            data-hosted-handoff-continue-lite=""
            onClick={() => (onContinueLite ? onContinueLite() : enterMobileLiteMode())}
            style={{
              ...ACTION_BASE,
              border: `1px solid ${BORDER}`,
              backgroundColor: SURFACE_SUBTLE,
              color: INK,
            }}
          >
            <span>{tr("hosted.continueLiteMobile")}</span>
          </button>
        </div>

        <p style={{ margin: 0, fontSize: 12, lineHeight: "18px", color: MUTED }}>
          {tr("hosted.mobileHandoffFootnote")}
        </p>
      </section>
    </main>
  );
}
