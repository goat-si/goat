// Calm, full-bordered Raft / control-plane recovery banner rendered on Fleet when quorum is lost or coordination is degraded.
// Zero one-sided accent bars, zero raw hex literals outside CSS var fallbacks, 100% EN/KO webT() keys.
import type { CSSProperties } from "react";
import {
  isControlPlaneDegraded,
  type HostControlPlaneMetadata,
  type HostControlPlaneState,
} from "./fleetControlMeta.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { formatFleetErrorMessage } from "./fleetErrorFormat.ts";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const FAINT = "var(--goat2-faint, #8F8F8F)";
const DANGER = "var(--goat2-danger-strong, #DC2626)";
const WARN = "var(--goat2-status-warn, #C27A0E)";

const textStyle = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: FONT,
  fontSize: size,
  lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

const ACTION_BUTTON_STYLE: CSSProperties = {
  alignItems: "center",
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  border: "none",
  borderRadius: 8,
  boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
  boxSizing: "border-box",
  cursor: "pointer",
  display: "inline-flex",
  flexShrink: 0,
  height: 28,
  justifyContent: "center",
  paddingInline: 10,
  whiteSpace: "nowrap",
  ...textStyle(12, 16, INK, 500),
};

interface RecoveryCopyKeys {
  readonly title: WebTranslationKey;
  readonly detail: WebTranslationKey;
  readonly critical: boolean;
}

function copyForControlPlaneState(controlPlane: HostControlPlaneMetadata): RecoveryCopyKeys {
  const effectiveState: HostControlPlaneState = controlPlane.superseded
    ? "superseded"
    : controlPlane.hasQuorum === false
      ? "quorum_lost"
      : controlPlane.raftServiceHealthy === false && controlPlane.state === "healthy"
        ? "reconnecting"
        : controlPlane.error !== null && controlPlane.state === "healthy"
          ? "failed"
          : controlPlane.state;

  switch (effectiveState) {
    case "quorum_lost":
      return {
        title: "fleet.raft.quorumLostTitle",
        detail: "fleet.raft.quorumLostDetail",
        critical: true,
      };
    case "no_leader":
      return {
        title: "fleet.raft.noLeaderTitle",
        detail: "fleet.raft.noLeaderDetail",
        critical: false,
      };
    case "superseded":
      return {
        title: "fleet.raft.supersededTitle",
        detail: "fleet.raft.supersededDetail",
        critical: true,
      };
    case "reconnecting":
      return {
        title: "fleet.raft.reconnectingTitle",
        detail: "fleet.raft.reconnectingDetail",
        critical: false,
      };
    case "failed":
      return {
        title: "fleet.raft.failedTitle",
        detail: "fleet.raft.failedDetail",
        critical: true,
      };
    default:
      return {
        title: "fleet.raft.degradedTitle",
        detail: "fleet.raft.degradedDetail",
        critical: false,
      };
  }
}

export interface FleetRaftRecoveryBannerProps {
  readonly controlPlane: HostControlPlaneMetadata | null;
  readonly onRetry?: (() => void) | undefined;
  readonly onDetails?: (() => void) | undefined;
}

export function FleetRaftRecoveryBanner(props: FleetRaftRecoveryBannerProps) {
  const { controlPlane, onRetry, onDetails } = props;
  const webT = useWebT();

  if (controlPlane === null || !isControlPlaneDegraded(controlPlane)) {
    return null;
  }

  const copy = copyForControlPlaneState(controlPlane);
  const dotColor = copy.critical ? DANGER : WARN;
  const borderToken = copy.critical
    ? "var(--goat2-danger-border, #F2C9C9)"
    : "var(--goat2-border-strong, #DADADA)";

  const metaParts: string[] = [];
  if (controlPlane.leaderName !== null) {
    metaParts.push(webT("fleet.raft.metaLeader", { name: controlPlane.leaderName }));
  }
  if (controlPlane.voterCount !== null) {
    metaParts.push(
      controlPlane.voterCount === 1
        ? webT("fleet.raft.metaVotersOne")
        : webT("fleet.raft.metaVotersOther", { count: controlPlane.voterCount }),
    );
  }

  return (
    <section
      data-fleet-raft-recovery-banner=""
      data-control-plane-state={controlPlane.state}
      role={copy.critical ? "alert" : "status"}
      aria-live={copy.critical ? undefined : "polite"}
      aria-label={webT("fleet.raft.bannerAria")}
      style={{
        alignItems: "flex-start",
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        borderRadius: 12,
        boxShadow: `${borderToken} 0px 0px 0px 1px inset`,
        boxSizing: "border-box",
        display: "flex",
        flexWrap: "wrap",
        gap: 12,
        justifyContent: "space-between",
        paddingBlock: 12,
        paddingInline: 14,
        width: "100%",
      }}
    >
      <div style={{ alignItems: "flex-start", display: "flex", flex: "1 1 260px", gap: 10, minWidth: 0 }}>
        <div
          aria-hidden
          style={{
            backgroundColor: dotColor,
            borderRadius: 999,
            flexShrink: 0,
            height: 7,
            marginTop: 6,
            width: 7,
          }}
        />
        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 3, minWidth: 0 }}>
          <div style={textStyle(13, 18, INK, 600)}>{webT(copy.title)}</div>
          <div style={textStyle(12, 17, MUTED)}>{webT(copy.detail)}</div>
          {metaParts.length > 0 ? (
            <div
              data-fleet-raft-meta=""
              style={{ ...textStyle(12, 16, FAINT), fontVariantNumeric: "tabular-nums" }}
            >
              {metaParts.join(" · ")}
            </div>
          ) : null}
          {controlPlane.error !== null ? (
            <div data-fleet-raft-error="" style={textStyle(12, 16, DANGER)}>
              {formatFleetErrorMessage(controlPlane.error)}
            </div>
          ) : null}
        </div>
      </div>

      {onRetry !== undefined || onDetails !== undefined ? (
        <div style={{ alignItems: "center", display: "flex", flexShrink: 0, flexWrap: "wrap", gap: 8 }}>
          {onRetry !== undefined ? (
            <button
              type="button"
              data-fleet-raft-retry=""
              onClick={onRetry}
              className="transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#2F6FED)]"
              style={ACTION_BUTTON_STYLE}
            >
              {webT("fleet.raft.retry")}
            </button>
          ) : null}
          {onDetails !== undefined ? (
            <button
              type="button"
              data-fleet-raft-details=""
              onClick={onDetails}
              className="transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#2F6FED)]"
              style={ACTION_BUTTON_STYLE}
            >
              {webT("fleet.raft.details")}
            </button>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
