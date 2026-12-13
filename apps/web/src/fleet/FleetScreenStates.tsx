// Matched-geometry loading, offline, and recoverable unavailable states for FleetScreen (UX-STATE-01).
import type { CSSProperties } from "react";
import { useWebT } from "../i18n/index.ts";
import { formatFleetErrorMessage } from "./fleetErrorFormat.ts";
import "../motion/microMotion.css";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const BORDER = "var(--goat2-border, #ECECEC)";
const SURFACE = "var(--goat2-surface, #FFFFFF)";
const SURFACE_SUBTLE = "var(--goat2-surface-subtle, #FAFAFA)";
const DANGER = "var(--goat2-danger-strong, #DC2626)";

const CARD_STYLE: CSSProperties = {
  backgroundColor: SURFACE,
  borderRadius: 12,
  boxShadow: `${BORDER} 0px 0px 0px 1px inset`,
  boxSizing: "border-box",
  padding: 16,
  width: "100%",
};

export function FleetLoadingSkeleton() {
  const tr = useWebT();
  return (
    <div
      role="status"
      aria-busy="true"
      aria-label={tr("fleet.status.loadingAria")}
      data-fleet-loading=""
      style={{ display: "flex", flexDirection: "column", gap: 16, width: "100%" }}
    >
      <span className="sr-only">{tr("fleet.status.loadingAria")}</span>
      <div
        data-goat-skeleton-delay=""
        aria-hidden="true"
        style={{ display: "flex", flexDirection: "column", gap: 16, width: "100%" }}
      >
        <div
          style={{
            backgroundColor: SURFACE_SUBTLE,
            borderRadius: 10,
            boxShadow: `${BORDER} 0px 0px 0px 1px inset`,
            display: "flex",
            gap: 16,
            padding: "10px 14px",
          }}
        >
          <span className="goat2-skeleton-bar" style={{ height: 14, width: 120 }} />
          <span className="goat2-skeleton-bar" style={{ height: 14, width: 148 }} />
        </div>

        <div style={{ ...CARD_STYLE, display: "flex", flexDirection: "column", gap: 14, minHeight: 168 }}>
          <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", gap: 12 }}>
            <span className="goat2-skeleton-bar" style={{ height: 14, width: 136 }} />
            <span className="goat2-skeleton-bar" style={{ height: 24, width: 88, borderRadius: 8 }} />
          </div>
          <div style={{ alignItems: "center", display: "flex", flex: 1, justifyContent: "center", gap: 28, paddingBlock: 16 }}>
            <span className="goat2-skeleton-bar" style={{ borderRadius: 12, height: 48, width: 124 }} />
            <span className="goat2-skeleton-bar" style={{ borderRadius: 12, height: 48, width: 124 }} />
          </div>
        </div>

        <div style={{ ...CARD_STYLE, display: "flex", flexDirection: "column", gap: 12 }}>
          {[0, 1, 2].map((index) => (
            <div
              key={index}
              style={{
                alignItems: "center",
                borderTop: index > 0 ? `1px solid ${BORDER}` : undefined,
                display: "flex",
                gap: 12,
                justifyContent: "space-between",
                paddingTop: index > 0 ? 12 : 0,
              }}
            >
              <div style={{ alignItems: "center", display: "flex", gap: 10, flex: 1, minWidth: 0 }}>
                <span className="goat2-skeleton-bar" style={{ borderRadius: 8, flexShrink: 0, height: 28, width: 28 }} />
                <div style={{ display: "flex", flexDirection: "column", gap: 6, flex: 1, maxWidth: 220 }}>
                  <span className="goat2-skeleton-bar" style={{ height: 13, width: index === 0 ? "66%" : "52%" }} />
                  <span className="goat2-skeleton-bar" style={{ height: 11, width: index === 0 ? "48%" : "38%" }} />
                </div>
              </div>
              <span className="goat2-skeleton-bar" style={{ height: 12, width: 72 }} />
              <span className="goat2-skeleton-bar" style={{ height: 12, width: 64 }} />
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

export function FleetOfflineCard() {
  const tr = useWebT();
  return (
    <div
      role="status"
      data-fleet-offline=""
      style={{
        ...CARD_STYLE,
        backgroundColor: SURFACE_SUBTLE,
        color: MUTED,
        fontFamily: FONT,
        fontSize: 13,
        lineHeight: "18px",
      }}
    >
      {tr("fleet.status.notConnected")}
    </div>
  );
}

export function FleetUnavailableCard({
  reason,
  onRetry,
}: {
  readonly reason: string;
  readonly onRetry?: (() => void) | undefined;
}) {
  const tr = useWebT();
  return (
    <div
      role="alert"
      data-fleet-unavailable=""
      style={{
        ...CARD_STYLE,
        alignItems: "center",
        boxShadow: "var(--goat2-danger-border, #F2C9C9) 0px 0px 0px 1px inset",
        display: "flex",
        flexWrap: "wrap",
        gap: 12,
        justifyContent: "space-between",
      }}
    >
      <div style={{ alignItems: "center", display: "flex", gap: 10, minWidth: 0, flex: "1 1 220px" }}>
        <span
          aria-hidden="true"
          style={{ backgroundColor: DANGER, borderRadius: 999, flexShrink: 0, height: 7, width: 7 }}
        />
        <span style={{ color: INK, fontFamily: FONT, fontSize: 13, lineHeight: "18px" }}>
          {formatFleetErrorMessage(reason)}
        </span>
      </div>
      {onRetry ? (
        <button
          type="button"
          data-fleet-unavailable-retry=""
          onClick={onRetry}
          className="transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#0169CC)]"
          style={{
            alignItems: "center",
            backgroundColor: SURFACE,
            border: "none",
            borderRadius: 8,
            boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
            boxSizing: "border-box",
            color: INK,
            cursor: "pointer",
            display: "inline-flex",
            flexShrink: 0,
            fontFamily: FONT,
            fontSize: 12,
            fontWeight: 500,
            height: 28,
            lineHeight: "16px",
            paddingInline: 10,
          }}
        >
          {tr("fleet.raft.retry")}
        </button>
      ) : null}
    </div>
  );
}
