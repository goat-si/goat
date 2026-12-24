// First-run onboarding J2: Join an existing Home machine via LAN mDNS or signed-in account peers,
// with a manual invite-code fallback when no peer is discovered yet.
import { useState, type CSSProperties, type FormEvent } from "react";
import { useWebT } from "../i18n/index.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import {
  cardSurfaceStyle,
  compactButtonStyle,
  disabledStyle,
  eyebrowStyle,
  ghostButtonStyle,
  headerMetaRowStyle,
  headerStackStyle,
  headingStyle,
  insetPanelStyle,
  primaryButtonStyle,
  secondaryButtonStyle,
  stepProgressStyle,
  subtitleStyle,
  textInputStyle,
} from "./onboardingStyles.ts";

export type DiscoveredPeerSource = "lan" | "account" | "tailnet";

export interface DiscoveredPeer {
  readonly id: string;
  readonly name: string;
  readonly source: DiscoveredPeerSource;
  readonly online: boolean;
  readonly platform?: string | undefined;
  readonly addressHint?: string | undefined;
}

export interface UnreachablePeer {
  readonly id: string;
  readonly name: string;
  readonly windows: boolean;
}

/** A peer row is one button (the whole row is the click target, no button nested in it): it fills the list width and
 * reads as the row it was before, the action shown as a pill at its end. */
const peerRowButtonStyle: CSSProperties = {
  boxSizing: "border-box",
  appearance: "none",
  width: "100%",
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 12,
  padding: "11px 12px",
  borderRadius: "var(--radius-control)",
  border: "1px solid var(--goat2-border)",
  backgroundColor: "var(--goat2-surface-subtle)",
  color: "inherit",
  font: "inherit",
  textAlign: "start",
  cursor: "pointer",
};

const peerRowPillStyle: CSSProperties = {
  ...secondaryButtonStyle,
  ...compactButtonStyle,
  flexShrink: 0,
  pointerEvents: "none",
};

export interface OnboardingJoinPeerProps {
  readonly peers: ReadonlyArray<DiscoveredPeer>;
  /** Computers on the tailnet whose GOAT does not answer yet (docs/design/pen-lan-off.md rule 4): its person opens Add
   * a machine there, then Refresh (onRescan); Windows ones never take a code join. */
  readonly unreachable?: ReadonlyArray<UnreachablePeer> | undefined;
  readonly scanning?: boolean | undefined;
  readonly connectingPeerId?: string | null | undefined;
  readonly stepCurrent?: number | undefined;
  readonly stepTotal?: number | undefined;
  readonly onConnectPeer: (peer: DiscoveredPeer) => void;
  readonly onRescan?: (() => void) | undefined;
  /** Offered on a computer that does not answer a code join yet, where this host adds machines over SSH: hands its
   * tailnet address to Add a machine. Without it such a row scans again (onRescan). */
  readonly onSshPeer?: ((peer: UnreachablePeer) => void) | undefined;
  readonly onSubmitInviteCode?: ((inviteCode: string) => void) | undefined;
  readonly onBack?: (() => void) | undefined;
  /** Replaces the subtitle (the tailnet join says why it shows up). */
  readonly subtitle?: string | undefined;
  /** Replaces "Back" on the bottom action (the tailnet join offers keeping this Mac on its own). */
  readonly backLabel?: string | undefined;
  /** Shown under the list (a join that ended without joining says why). */
  readonly notice?: string | null | undefined;
}

export function OnboardingJoinPeer({
  peers,
  unreachable = [],
  scanning = false,
  connectingPeerId = null,
  stepCurrent,
  stepTotal,
  onConnectPeer,
  onRescan,
  onSshPeer,
  onSubmitInviteCode,
  onBack,
  subtitle,
  backLabel,
  notice = null,
}: OnboardingJoinPeerProps) {
  const webT = useWebT();
  const [manualOpen, setManualOpen] = useState(false);
  const [inviteCode, setInviteCode] = useState("");
  const imeForm = useImeSafeFormProps(); // issue 5660: an IME Enter never submits the invite form

  const lanPeers = peers.filter((peer) => peer.source === "lan");
  const accountPeers = peers.filter((peer) => peer.source === "account");
  const tailnetPeers = peers.filter((peer) => peer.source === "tailnet");
  // Every row is a button (TS-2): a computer whose GOAT does not answer yet shows only when a person can act on it (Add
  // a machine over SSH, or scan again); with neither it would be a row that does nothing.
  const actionableUnreachable = onSshPeer || onRescan ? unreachable : [];
  const isEmpty = !scanning && peers.length === 0 && actionableUnreachable.length === 0;
  const showManualForm = Boolean(onSubmitInviteCode) && (manualOpen || isEmpty);
  const isConnecting = connectingPeerId !== null;
  const trimmedCode = inviteCode.trim();

  const handleManualSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!onSubmitInviteCode || trimmedCode.length === 0 || isConnecting) return;
    onSubmitInviteCode(trimmedCode);
  };

  const renderPeerGroup = (
    groupId: DiscoveredPeerSource,
    title: string,
    groupPeers: ReadonlyArray<DiscoveredPeer>,
  ) => {
    if (groupPeers.length === 0) return null;
    const tagLabel =
      groupId === "lan"
        ? webT("onboarding.j2.peerLanTag")
        : groupId === "tailnet"
          ? webT("onboarding.j2.peerTailnetTag")
          : webT("onboarding.j2.peerAccountTag");

    return (
      <div
        data-peer-group={groupId}
        style={{ display: "flex", flexDirection: "column", gap: 8 }}
      >
        <h2
          style={{
            margin: 0,
            fontSize: 12,
            lineHeight: "16px",
            fontWeight: 600,
            color: "var(--goat2-muted)",
          }}
        >
          {title}
        </h2>
        <ul
          style={{
            listStyle: "none",
            margin: 0,
            padding: 0,
            display: "flex",
            flexDirection: "column",
            gap: 8,
          }}
        >
          {groupPeers.map((peer) => {
            const isPeerConnecting = connectingPeerId === peer.id;
            const connectDisabled = !peer.online || isConnecting;
            const statusLabel = peer.online
              ? webT("onboarding.j2.peerOnline")
              : webT("onboarding.j2.peerOffline");

            return (
              <li
                key={peer.id}
                data-peer-id={peer.id}
                data-peer-source={peer.source}
              >
                <button
                  type="button"
                  data-peer-row=""
                  data-peer-connect={peer.id}
                  disabled={connectDisabled}
                  onClick={() => onConnectPeer(peer)}
                  style={{ ...peerRowButtonStyle, ...disabledStyle(connectDisabled) }}
                >
                  <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
                    <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                      <span
                        aria-hidden="true"
                        style={{
                          width: 7,
                          height: 7,
                          borderRadius: 999,
                          flexShrink: 0,
                          backgroundColor: peer.online
                            ? "var(--goat2-status-ready)"
                            : "var(--goat2-status-idle)",
                        }}
                      />
                      <span
                        style={{
                          fontSize: 13.5,
                          lineHeight: "18px",
                          fontWeight: 600,
                          color: "var(--goat2-ink)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {peer.name}
                      </span>
                      <span
                        style={{
                          fontSize: 12,
                          lineHeight: "16px",
                          fontWeight: 500,
                          color: "var(--goat2-muted)",
                          backgroundColor: "var(--goat2-surface-muted)",
                          border: "1px solid var(--goat2-border)",
                          borderRadius: "var(--radius-control)",
                          paddingInline: 7,
                          flexShrink: 0,
                        }}
                      >
                        {tagLabel}
                      </span>
                    </div>

                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 8,
                        fontSize: 12,
                        lineHeight: "16px",
                        color: "var(--goat2-faint)",
                      }}
                    >
                      <span>{statusLabel}</span>
                      {peer.platform ? <span aria-hidden="true">·</span> : null}
                      {peer.platform ? <span>{peer.platform}</span> : null}
                      {peer.addressHint ? <span aria-hidden="true">·</span> : null}
                      {peer.addressHint ? <span>{peer.addressHint}</span> : null}
                    </div>
                  </div>

                  <span style={peerRowPillStyle}>
                    {isPeerConnecting
                      ? webT("onboarding.j2.connectingAction")
                      : webT("onboarding.j2.connectAction")}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      </div>
    );
  };

  return (
    <section
      data-onboarding-surface="true"
      data-onboarding-step="j2"
      aria-label={webT("onboarding.j2.title")}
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
        <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
          <h1 style={headingStyle}>{webT("onboarding.j2.title")}</h1>
          {onRescan ? (
            <button
              type="button"
              data-onboarding-btn="secondary"
              data-onboarding-action="rescan"
              disabled={scanning || isConnecting}
              onClick={onRescan}
              style={{
                ...secondaryButtonStyle,
                ...compactButtonStyle,
                flexShrink: 0,
                ...disabledStyle(scanning || isConnecting),
              }}
            >
              {webT("onboarding.j2.rescan")}
            </button>
          ) : null}
        </div>
        <p style={subtitleStyle}>{subtitle ?? webT("onboarding.j2.subtitle")}</p>
      </header>

      {scanning ? (
        <div
          role="status"
          aria-live="polite"
          data-onboarding-scanning="true"
          style={{
            ...insetPanelStyle,
            flexDirection: "row",
            alignItems: "center",
            gap: 10,
            paddingBlock: 11,
          }}
        >
          <span
            aria-hidden="true"
            style={{
              width: 8,
              height: 8,
              borderRadius: 999,
              backgroundColor: "var(--goat2-status-info)",
              flexShrink: 0,
            }}
          />
          <span style={{ fontSize: 13, lineHeight: "18px", color: "var(--goat2-muted)" }}>
            {webT("onboarding.j2.scanning")}
          </span>
        </div>
      ) : null}

      {isEmpty ? (
        <div data-onboarding-empty="true" style={insetPanelStyle}>
          <p
            style={{
              margin: 0,
              fontSize: 13.5,
              lineHeight: "19px",
              fontWeight: 600,
              color: "var(--goat2-ink)",
            }}
          >
            {webT("onboarding.j2.emptyTitle")}
          </p>
          <p style={{ margin: 0, fontSize: 12.5, lineHeight: "18px", color: "var(--goat2-muted)" }}>
            {webT("onboarding.j2.emptyBody")}
          </p>
        </div>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
          {renderPeerGroup("tailnet", webT("onboarding.j2.tailnetSection"), tailnetPeers)}
          {renderPeerGroup("lan", webT("onboarding.j2.lanSection"), lanPeers)}
          {renderPeerGroup("account", webT("onboarding.j2.accountSection"), accountPeers)}
          {actionableUnreachable.length > 0 ? (
            <div data-peer-group="unreachable" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <h2 style={{ margin: 0, fontSize: 12, lineHeight: "16px", fontWeight: 600, color: "var(--goat2-muted)" }}>
                {webT("onboarding.j2.unreachableSection")}
              </h2>
              <ul style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 8 }}>
                {actionableUnreachable.map((peer) => {
                  const hint = onSshPeer
                    ? webT("onboarding.j2.sshHint")
                    : peer.windows
                      ? webT("onboarding.j2.windowsHint")
                      : webT("onboarding.j2.unreachableHint");
                  const details = (
                    <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
                      <span
                        style={{
                          fontSize: 13.5,
                          lineHeight: "18px",
                          fontWeight: 600,
                          color: "var(--goat2-ink)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {peer.name}
                      </span>
                      <span style={{ fontSize: 12, lineHeight: "16px", color: "var(--goat2-faint)" }}>
                        {hint}
                      </span>
                    </div>
                  );
                  const recheckDisabled = scanning || isConnecting;
                  return (
                    <li key={peer.id} data-peer-unreachable={peer.id}>
                      {onSshPeer ? (
                        <button
                          type="button"
                          data-peer-row=""
                          data-peer-ssh={peer.id}
                          disabled={isConnecting}
                          onClick={() => onSshPeer(peer)}
                          style={{ ...peerRowButtonStyle, ...disabledStyle(isConnecting) }}
                        >
                          {details}
                          <span style={peerRowPillStyle}>{webT("onboarding.j2.sshAction")}</span>
                        </button>
                      ) : (
                        <button
                          type="button"
                          data-peer-row=""
                          data-peer-recheck={peer.id}
                          disabled={recheckDisabled}
                          onClick={onRescan}
                          style={{ ...peerRowButtonStyle, ...disabledStyle(recheckDisabled) }}
                        >
                          {details}
                          <span style={peerRowPillStyle}>{webT("onboarding.j2.rescan")}</span>
                        </button>
                      )}
                    </li>
                  );
                })}
              </ul>
            </div>
          ) : null}
        </div>
      )}

      {notice ? (
        <p role="status" data-onboarding-notice="true" style={{ margin: 0, fontSize: 12.5, lineHeight: "18px", color: "var(--goat2-muted)" }}>
          {notice}
        </p>
      ) : null}

      {onSubmitInviteCode ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          {!isEmpty ? (
            <button
              type="button"
              data-onboarding-btn="ghost"
              data-onboarding-action="toggle-manual-invite"
              aria-expanded={showManualForm}
              onClick={() => setManualOpen((prev) => !prev)}
              style={{ ...ghostButtonStyle, alignSelf: "flex-start", paddingInline: 4 }}
            >
              {webT("onboarding.j2.manualFallback")}
            </button>
          ) : null}

          {showManualForm ? (
            <form
              {...imeForm}
              data-onboarding-manual-form="true"
              onSubmit={handleManualSubmit}
              style={{ display: "flex", gap: 8, alignItems: "center" }}
            >
              <input
                type="text"
                value={inviteCode}
                onChange={(event) => setInviteCode(event.target.value)}
                placeholder={webT("onboarding.j2.manualPlaceholder")}
                aria-label={webT("onboarding.j2.manualPlaceholder")}
                disabled={isConnecting}
                style={{ ...textInputStyle, flex: "1 1 auto" }}
              />
              <button
                type="submit"
                data-onboarding-btn="primary"
                disabled={trimmedCode.length === 0 || isConnecting}
                style={{
                  ...primaryButtonStyle,
                  ...compactButtonStyle,
                  flexShrink: 0,
                  ...disabledStyle(trimmedCode.length === 0 || isConnecting),
                }}
              >
                {webT("onboarding.action.continue")}
              </button>
            </form>
          ) : null}
        </div>
      ) : null}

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
            disabled={isConnecting}
            onClick={onBack}
            style={{ ...ghostButtonStyle, ...disabledStyle(isConnecting) }}
          >
            {backLabel ?? webT("onboarding.action.back")}
          </button>
        </div>
      ) : null}
    </section>
  );
}
