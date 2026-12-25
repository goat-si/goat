// M6 All-Hosts-Offline full-screen fallback (§6.8 Step 5), Ultra Tier Gate, and Focus-Trapped Session Revoked Dialog (#364, #443).
import { useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import "../auth/recessedOnboarding.css";
import { deferredSurface } from "../deferredSurface.ts";
import { GoatEmblem } from "../auth/CloudAuthGate.tsx";
import { useWebT } from "../i18n/index.ts";
import {
  ChevronDownIcon,
  CircleAlertIcon,
  ExternalLinkIcon,
  LockIcon,
  RefreshCwIcon,
  ServerIcon,
} from "../solarEntry.ts";
import {
  buildNativeAppDeepLink,
  hostedTimeText,
  retryHostedConnection,
  sortHostsOnlineFirst,
  type HostedHostEntry,
} from "./hostedRuntime.ts";

/** Artifacts saved in this browser: its own chunk, and nothing in its place when that does not load. */
const SavedArtifacts = deferredSurface(() => import("../artifacts/offline/OfflineArtifactsSection.tsx").then((m) => m.OfflineArtifactsSection), { failed: () => null });

const FONT = '"SF Pro", system-ui, sans-serif';
const MONO = "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace";
const INK = "var(--onb-fg-primary)";
const MUTED = "var(--onb-fg-muted)";
const BORDER = "var(--onb-border-subtle)";
const WELL = "var(--onb-well)";
const BEVEL_INNER = "var(--onb-bevel-inner)";
const READY = "var(--goat2-status-ready, #1F9D55)";

const PAGE_SHELL: CSSProperties = {
  minHeight: "100dvh",
  width: "100%",
  boxSizing: "border-box",
  backgroundColor: WELL,
  color: INK,
  display: "flex",
  alignItems: "flex-start",
  justifyContent: "center",
  padding: "32px 20px",
  fontFamily: FONT,
};

const CARD_SHELL: CSSProperties = {
  width: "100%",
  maxWidth: 480,
  margin: "auto",
  padding: 24,
  display: "flex",
  flexDirection: "column",
  gap: 20,
  boxSizing: "border-box",
};

const PRIMARY_BTN: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 8,
  minHeight: 40,
  padding: "8px 16px",
  fontFamily: FONT,
  fontSize: 13,
  fontWeight: 500,
  cursor: "pointer",
  textDecoration: "none",
};

const SECONDARY_BTN: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 8,
  minHeight: 40,
  padding: "8px 14px",
  fontFamily: FONT,
  fontSize: 13,
  fontWeight: 500,
  cursor: "pointer",
  textDecoration: "none",
};

const ICON_BADGE: CSSProperties = {
  width: 36,
  height: 36,
  borderRadius: "var(--radius-control)",
  color: INK,
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
};

/** §6.8 Step 5: Full-screen calm offline state when every linked fleet host is offline. */
export function AllHostsOfflineScreen({
  hosts,
  retrying = false,
  onRetry,
  onSignOut,
}: {
  readonly hosts: ReadonlyArray<HostedHostEntry>;
  readonly retrying?: boolean;
  readonly onRetry?: () => void;
  readonly onSignOut?: () => void;
}) {
  const tr = useWebT();
  const [guideOpen, setGuideOpen] = useState(false);
  const sorted = sortHostsOnlineFirst(hosts);

  return (
    <main data-hosted-all-offline="" aria-labelledby="hosted-all-offline-title" style={PAGE_SHELL}>
      <section className="goat2-onb-card" style={CARD_SHELL}>
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
            <GoatEmblem size={28} />
            <div style={ICON_BADGE} aria-hidden="true">
              <ServerIcon size={18} />
            </div>
          </div>
          <h1
            id="hosted-all-offline-title"
            className="goat2-onb-heading"
            style={{ margin: 0, fontSize: 18, fontWeight: 600, letterSpacing: "-0.01em", color: INK }}
          >
            {tr("hosted.allOfflineTitle")}
          </h1>
          <p className="goat2-onb-copy" style={{ margin: 0, fontSize: 13.5, lineHeight: 1.55, color: MUTED }}>
            {tr("hosted.allOfflineSubtitle")}
          </p>
        </div>

        <div
          className="goat2-onb-well"
          style={{
            overflow: "hidden",
          }}
        >
          <div
            style={{
              padding: "10px 14px",
              borderBottom: `1px solid ${BORDER}`,
              fontSize: 12,
              fontWeight: 600,
              color: MUTED,
            }}
          >
            {tr("hosted.knownHostsLabel")}
          </div>
          {sorted.length === 0 ? (
            <div style={{ padding: "14px", fontSize: 13, color: MUTED }}>
              {tr("hosted.noKnownHosts")}
            </div>
          ) : (
            <ul style={{ listStyle: "none", margin: 0, padding: 0 }}>
              {sorted.map((host, idx) => (
                <li
                  key={host.nodeId}
                  data-hosted-offline-host={host.nodeId}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 12,
                    padding: "11px 14px",
                    borderTop: idx > 0 ? `1px solid ${BORDER}` : undefined,
                  }}
                >
                  <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                    <span style={{ fontSize: 13, fontWeight: 500, color: INK }}>{host.name}</span>
                    <span style={{ fontSize: 12, color: MUTED }}>{host.os}</span>
                  </div>
                  <div
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 6,
                      fontSize: 12,
                      color: MUTED,
                      fontVariantNumeric: "tabular-nums",
                      whiteSpace: "nowrap",
                    }}
                  >
                    <span
                      aria-hidden="true"
                      style={{
                        width: 6,
                        height: 6,
                        borderRadius: "50%",
                        backgroundColor: host.online ? READY : MUTED,
                      }}
                    />
                    <span>
                      {host.online
                        ? tr("hosted.hostOnline")
                        : tr("hosted.hostLastSeen", { time: hostedTimeText(host.lastSeenLabel, tr) })}
                    </span>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </div>

        <SavedArtifacts />

        <div style={{ display: "flex", flexWrap: "wrap", gap: 10 }}>
          <button
            type="button"
            className="goat2-onb-btn-primary"
            data-hosted-all-offline-retry=""
            disabled={retrying}
            onClick={() => (onRetry ? onRetry() : retryHostedConnection())}
            style={{
              ...PRIMARY_BTN,
              flex: "1 1 180px",
              cursor: retrying ? "not-allowed" : "pointer",
              opacity: retrying ? 0.6 : 1,
            }}
          >
            <RefreshCwIcon size={14} />
            <span>{tr("authGate.retryConnection")}</span>
          </button>
          {onSignOut ? (
            <button
              type="button"
              className="goat2-onb-btn-secondary"
              data-hosted-all-offline-signout=""
              onClick={onSignOut}
              style={SECONDARY_BTN}
            >
              {tr("hosted.signOut")}
            </button>
          ) : null}
        </div>

        <div
          className="goat2-onb-well"
        >
          <button
            type="button"
            aria-expanded={guideOpen}
            data-hosted-bring-online-toggle=""
            onClick={() => setGuideOpen((v) => !v)}
            style={{
              width: "100%",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              padding: "11px 14px",
              border: "none",
              background: "transparent",
              color: INK,
              fontFamily: FONT,
              fontSize: 13,
              fontWeight: 500,
              cursor: "pointer",
              textAlign: "left",
            }}
          >
            <span>{tr("hosted.howToBringOnlineTitle")}</span>
            <ChevronDownIcon
              size={14}
              style={{
                color: MUTED,
                transform: guideOpen ? "rotate(180deg)" : undefined,
                transition: "transform 120ms ease",
              }}
            />
          </button>
          {guideOpen ? (
            <div
              data-hosted-bring-online-steps=""
              className="goat2-onb-copy"
              style={{
                padding: "0 14px 14px",
                borderTop: `1px solid ${BORDER}`,
                display: "flex",
                flexDirection: "column",
                gap: 8,
                fontSize: 12,
                lineHeight: "18px",
                color: MUTED,
              }}
            >
              <p style={{ margin: "10px 0 0" }}>{tr("hosted.howToBringOnlineStep1")}</p>
              <p style={{ margin: 0 }}>{tr("hosted.howToBringOnlineStep2")}</p>
              <code
                style={{
                  display: "block",
                  padding: "7px 10px",
                  borderRadius: "calc(var(--radius-control) - 2px)",
                  border: `1px solid ${BORDER}`,
                  backgroundColor: BEVEL_INNER,
                  color: INK,
                  fontFamily: MONO,
                  fontSize: 12,
                }}
              >
                {tr("hosted.hostStatusCommand")}
              </code>
            </div>
          ) : null}
        </div>
      </section>
    </main>
  );
}

/** Shown when signed-in account does not carry the Ultra browserWorkspace entitlement claim. */
export function HostedTierGatedScreen({
  activeNodeId,
  onOpenNativeApp,
  onSignOut,
}: {
  readonly activeNodeId: string | null;
  readonly onOpenNativeApp?: (href: string) => void;
  readonly onSignOut?: () => void;
}) {
  const tr = useWebT();
  const deepLink = buildNativeAppDeepLink(activeNodeId);

  return (
    <main data-hosted-tier-gated="" aria-labelledby="hosted-tier-gated-title" style={PAGE_SHELL}>
      <section className="goat2-onb-card" style={CARD_SHELL}>
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
            <GoatEmblem size={28} />
            <div style={ICON_BADGE} aria-hidden="true">
              <LockIcon size={18} />
            </div>
          </div>
          <h1
            id="hosted-tier-gated-title"
            className="goat2-onb-heading"
            style={{ margin: 0, fontSize: 18, fontWeight: 600, letterSpacing: "-0.01em", color: INK }}
          >
            {tr("hosted.tierGatedTitle")}
          </h1>
          <p className="goat2-onb-copy" style={{ margin: 0, fontSize: 13.5, lineHeight: 1.55, color: MUTED }}>
            {tr("hosted.tierGatedBody")}
          </p>
        </div>

        <div style={{ display: "flex", flexWrap: "wrap", gap: 10 }}>
          <a
            href={deepLink}
            className="goat2-onb-btn-primary"
            data-hosted-tier-open-desktop=""
            onClick={(e) => {
              if (onOpenNativeApp) {
                e.preventDefault();
                onOpenNativeApp(deepLink);
              }
            }}
            style={{ ...PRIMARY_BTN, flex: "1 1 200px" }}
          >
            <ExternalLinkIcon size={14} />
            <span>{tr("hosted.openDesktopApp")}</span>
          </a>
          {onSignOut ? (
            <button
              type="button"
              className="goat2-onb-btn-secondary"
              data-hosted-tier-signout=""
              onClick={onSignOut}
              style={SECONDARY_BTN}
            >
              {tr("hosted.signOut")}
            </button>
          ) : null}
        </div>
      </section>
    </main>
  );
}

/**
 * Blocking focus-trapped dialog when the hosted session or WS ticket is revoked (401/403).
 * Never redirects silently so the user explicitly acknowledges re-authentication.
 */
export function HostedSessionRevokedDialog({
  onSignInAgain,
  onOpenNativeApp,
  activeNodeId = null,
}: {
  readonly onSignInAgain: () => void;
  readonly onOpenNativeApp?: (href: string) => void;
  readonly activeNodeId?: string | null;
}) {
  const tr = useWebT();
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const hasAutoFocused = useRef(false);
  const deepLink = buildNativeAppDeepLink(activeNodeId);

  const focusPrimaryOnMount = (node: HTMLButtonElement | null): void => {
    if (node && !hasAutoFocused.current) {
      hasAutoFocused.current = true;
      node.focus();
    }
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (event.key !== "Tab") return;
    const container = dialogRef.current;
    if (!container) return;
    const focusables = Array.from(
      container.querySelectorAll<HTMLElement>(
        'button:not([disabled]), a[href], input:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    );
    if (focusables.length === 0) {
      event.preventDefault();
      return;
    }
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (!first || !last) return;
    const active = document.activeElement;
    if (event.shiftKey) {
      if (active === first || !container.contains(active)) {
        event.preventDefault();
        last.focus();
      }
    } else if (active === last || !container.contains(active)) {
      event.preventDefault();
      first.focus();
    }
  };

  return (
    <div
      data-hosted-session-revoked=""
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 80,
        overflowY: "auto",
        backgroundColor: "rgba(13, 13, 13, 0.48)",
        display: "flex",
        alignItems: "flex-start",
        justifyContent: "center",
        padding: 20,
        fontFamily: FONT,
      }}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby="hosted-session-revoked-title"
        aria-describedby="hosted-session-revoked-body"
        className="goat2-onb-card"
        onKeyDown={handleKeyDown}
        style={{
          width: "100%",
          maxWidth: 420,
          margin: "auto",
          padding: 24,
          display: "flex",
          flexDirection: "column",
          gap: 16,
          boxSizing: "border-box",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <div className="goat2-onb-well" style={ICON_BADGE} aria-hidden="true">
            <CircleAlertIcon size={18} />
          </div>
          <h2
            id="hosted-session-revoked-title"
            className="goat2-onb-heading"
            style={{ margin: 0, fontSize: 18, fontWeight: 600, color: INK }}
          >
            {tr("hosted.sessionRevokedTitle")}
          </h2>
        </div>

        <p
          id="hosted-session-revoked-body"
          className="goat2-onb-copy"
          style={{ margin: 0, fontSize: 13.5, lineHeight: 1.55, color: MUTED }}
        >
          {tr("hosted.sessionRevokedBody")}
        </p>

        <div style={{ display: "flex", flexWrap: "wrap", gap: 10 }}>
          <button
            ref={focusPrimaryOnMount}
            type="button"
            className="goat2-onb-btn-primary"
            data-hosted-session-signin=""
            onClick={onSignInAgain}
            style={{ ...PRIMARY_BTN, flex: "1 1 160px" }}
          >
            {tr("hosted.signInAgain")}
          </button>
          <a
            href={deepLink}
            className="goat2-onb-btn-secondary"
            data-hosted-session-open-app=""
            onClick={(e) => {
              if (onOpenNativeApp) {
                e.preventDefault();
                onOpenNativeApp(deepLink);
              }
            }}
            style={SECONDARY_BTN}
          >
            <ExternalLinkIcon size={14} />
            <span>{tr("hosted.openDesktopApp")}</span>
          </a>
        </div>
      </div>
    </div>
  );
}
