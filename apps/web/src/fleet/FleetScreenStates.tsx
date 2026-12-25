// The offline and the recoverable unavailable state for FleetScreen (UX-STATE-01).
import type { CSSProperties } from "react";
import { useWebT } from "../i18n/index.ts";
import { formatFleetErrorMessage } from "./fleetErrorFormat.ts";
import { CARD_SURFACE } from "../cardSurface.ts";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const SURFACE = "var(--goat2-surface, #FFFFFF)";
const SURFACE_SUBTLE = "var(--goat2-surface-subtle, #FAFAFA)";
const DANGER = "var(--goat2-danger-strong, #DC2626)";

const CARD_STYLE: CSSProperties = {
  ...CARD_SURFACE,
  boxSizing: "border-box",
  padding: 16,
  width: "100%",
};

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
}: {
  readonly reason: string;
}) {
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
    </div>
  );
}
