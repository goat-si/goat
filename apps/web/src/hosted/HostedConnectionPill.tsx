// M6 TopBar Connection-Path Pill, Host Switcher, and Primary Hub Offline Fallback Banner (#364 §2).
import { useEffect, useRef, useState, type CSSProperties, type RefObject } from "react";
import { useShallow } from "zustand/react/shallow";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { consumeEscape, isNonBlockingOverlay, MODAL_SELECTOR } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  ChevronDownIcon,
  ExternalLinkIcon,
  LockIcon,
  RefreshCwIcon,
} from "../solarEntry.ts";
import {
  hostedTimeText,
  buildNativeAppDeepLink,
  retryHostedConnection,
  selectHostedNode,
  sortHostsOnlineFirst,
  type HostedConnectionPath,
  type HostedHostEntry,
} from "./hostedRuntime.ts";
import { reloadHostedWeb, useHostedVersionStore } from "./hostedVersion.ts";

const FONT = "var(--font-sans)";
const MONO = "var(--font-mono)";
const INK = "var(--fg-primary, var(--goat2-ink))";
const MUTED = "var(--fg-muted, var(--goat2-muted))";
const BORDER = "var(--border-subtle, var(--goat2-border))";
const INPUT_BORDER = "var(--border-bevel-inner, var(--goat2-input-border))";
const SURFACE = "var(--surface-popover, var(--goat2-surface))";
const SURFACE_SUBTLE = "var(--surface-code-well, var(--goat2-surface-subtle))";
const READY = "var(--signal-success, var(--goat2-status-ready))";
const WARN = "var(--signal-warning, var(--goat2-status-warn))";

const PILL_BTN: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: 6,
  height: 26,
  padding: "0 10px",
  borderRadius: 999,
  border: `1px solid ${BORDER}`,
  backgroundColor: SURFACE,
  color: INK,
  fontFamily: FONT,
  fontSize: 12,
  fontWeight: 500,
  fontVariantNumeric: "tabular-nums",
  cursor: "pointer",
  whiteSpace: "nowrap",
};

const POPOVER_STYLE: CSSProperties = {
  position: "absolute",
  top: "calc(100% + 6px)",
  right: 0,
  zIndex: 55,
  width: 280,
  maxWidth: "calc(100vw - 24px)",
  backgroundColor: SURFACE,
  border: `1px solid ${BORDER}`,
  borderRadius: "var(--radius-row)",
  padding: 12,
  display: "flex",
  flexDirection: "column",
  gap: 10,
  boxSizing: "border-box",
};

function pathLabelKey(path: HostedConnectionPath): WebTranslationKey {
  switch (path) {
    case "local":
      return "hosted.pathLocal";
    case "lan":
      return "hosted.pathLan";
    case "tailnet":
      return "hosted.pathTailnet";
    case "relay_e2ee":
      return "hosted.pathRelayE2ee";
    case "reconnecting":
      return "hosted.pathReconnecting";
    case "offline":
      return "hosted.pathOffline";
  }
}

function pathDotColor(path: HostedConnectionPath): string {
  if (path === "local" || path === "lan" || path === "tailnet" || path === "relay_e2ee") return READY;
  if (path === "reconnecting") return WARN;
  return MUTED;
}

function popoverPositionStyle(compact: boolean, popoverAlign: "left" | "right"): CSSProperties {
  if (compact) {
    return {
      ...POPOVER_STYLE,
      position: "fixed",
      top: 62,
      left: 12,
      right: 12,
      width: "auto",
      maxWidth: 366,
    };
  }
  if (popoverAlign === "left") {
    return { ...POPOVER_STYLE, left: 0, right: "auto" };
  }
  return POPOVER_STYLE;
}

export function HostedUpdatePill({
  onReload,
}: {
  readonly onReload?: () => void;
} = {}) {
  const tr = useWebT();
  const version = useHostedVersionStore(useShallow((snapshot) => ({ updateAvailable: snapshot.updateAvailable, latest: snapshot.latest })));
  if (!version.updateAvailable || !version.latest) return null;

  return (
    <button
      type="button"
      data-hosted-update-pill=""
      onClick={() => (onReload ? onReload() : reloadHostedWeb())}
      style={{
        ...PILL_BTN,
        border: `1px solid ${INPUT_BORDER}`,
        backgroundColor: SURFACE_SUBTLE,
      }}
    >
      <RefreshCwIcon size={11} style={{ color: INK, flexShrink: 0 }} />
      <span>{tr("hosted.updateAvailableReload")}</span>
    </button>
  );
}

function useHostedPopoverDismiss(
  open: boolean,
  setOpen: (next: boolean) => void,
  containerRef: RefObject<HTMLDivElement | null>,
  triggerRef: RefObject<HTMLButtonElement | null>,
) {
  // oxlint-disable-next-line goat/react-effect-budget -- dismiss hosted popover on outside pointerdown and IME-safe Escape with trigger focus restoration
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      const root = containerRef.current;
      if (!root) return;
      if (event.target instanceof Node && root.contains(event.target)) return;
      setOpen(false);
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || isImeComposingEvent(event)) return;
      const root = containerRef.current;
      if (root) {
        for (const modal of document.querySelectorAll(MODAL_SELECTOR)) {
          if (!isNonBlockingOverlay(modal) && !root.contains(modal)) return;
        }
      }
      consumeEscape(event);
      setOpen(false);
      triggerRef.current?.focus();
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open, setOpen, containerRef, triggerRef]);
}

export function HostedConnectionPill({
  path,
  relayHost,
  activeNodeId,
  compact = false,
  popoverAlign = "right",
  onOpenNativeApp,
  onSignOut,
}: {
  readonly path: HostedConnectionPath;
  readonly relayHost: string;
  readonly activeNodeId: string | null;
  readonly compact?: boolean;
  readonly popoverAlign?: "left" | "right";
  readonly onOpenNativeApp?: (href: string) => void;
  readonly onSignOut?: () => void;
}) {
  const tr = useWebT();
  const [open, setOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const running = useHostedVersionStore((snapshot) => snapshot.running);
  const deepLink = buildNativeAppDeepLink(activeNodeId);
  useHostedPopoverDismiss(open, setOpen, containerRef, triggerRef);

  return (
    <div
      ref={containerRef}
      data-hosted-connection-pill=""
      style={{ position: "relative", display: "inline-flex" }}
    >
      <button
        ref={triggerRef}
        type="button"
        aria-expanded={open}
        aria-haspopup="dialog"
        data-hosted-path-trigger=""
        onClick={() => setOpen((v) => !v)}
        style={{
          ...PILL_BTN,
          ...(compact ? { minHeight: 44, minWidth: 44, height: "auto", padding: "0 10px" } : {}),
        }}
      >
        <span
          aria-hidden="true"
          style={{
            width: 7,
            height: 7,
            borderRadius: "50%",
            backgroundColor: pathDotColor(path),
            flexShrink: 0,
          }}
        />
        {path === "relay_e2ee" ? <LockIcon size={11} style={{ color: MUTED, flexShrink: 0 }} /> : null}
        <span>{tr(pathLabelKey(path))}</span>
      </button>

      {open ? (
        <div
          role="dialog"
          aria-label={tr("hosted.connectionDetailsTitle")}
          data-hosted-path-popover=""
          style={popoverPositionStyle(compact, popoverAlign)}
        >
          <div style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK }}>
            {tr("hosted.connectionDetailsTitle")}
          </div>
          <div style={{ fontFamily: FONT, fontSize: 12, color: MUTED, lineHeight: "17px" }}>
            {path === "relay_e2ee"
              ? tr("hosted.e2eeRelaySummary", { relay: relayHost })
              : tr("hosted.directPathSummary")}
          </div>
          <div
            style={{
              backgroundColor: SURFACE_SUBTLE,
              border: `1px solid ${BORDER}`,
              borderRadius: "calc(var(--radius-control) - 2px)",
              padding: "7px 10px",
              fontFamily: MONO,
              fontSize: 12,
              color: INK,
              fontVariantNumeric: "tabular-nums",
              display: "flex",
              flexDirection: "column",
              gap: 3,
            }}
          >
            <span>
              {tr("hosted.pathLabel")}: {tr(pathLabelKey(path))}
            </span>
            {running ? (
              <span data-hosted-build-stamp="" style={{ color: MUTED }}>
                {tr("hosted.buildLabel")}: {running.channel} · {running.shortCommit}
              </span>
            ) : null}
          </div>
          <a
            href={deepLink}
            data-hosted-open-native-app=""
            onClick={(e) => {
              if (onOpenNativeApp) {
                e.preventDefault();
                onOpenNativeApp(deepLink);
              }
            }}
            style={{
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              gap: 6,
              minHeight: 32,
              padding: "5px 10px",
              borderRadius: "calc(var(--radius-control) - 2px)",
              border: `1px solid ${INPUT_BORDER}`,
              backgroundColor: SURFACE,
              color: INK,
              fontFamily: FONT,
              fontSize: 12,
              fontWeight: 500,
              textDecoration: "none",
            }}
          >
            <ExternalLinkIcon size={12} />
            <span>{tr("hosted.openNativeApp")}</span>
          </a>
          {onSignOut ? (
            <button
              type="button"
              data-hosted-popover-signout=""
              onClick={() => {
                setOpen(false);
                onSignOut();
              }}
              style={{
                display: "inline-flex",
                alignItems: "center",
                justifyContent: "center",
                minHeight: 30,
                padding: "4px 10px",
                borderRadius: "calc(var(--radius-control) - 2px)",
                border: `1px solid ${BORDER}`,
                backgroundColor: "transparent",
                color: MUTED,
                fontFamily: FONT,
                fontSize: 12,
                fontWeight: 500,
                cursor: "pointer",
              }}
            >
              {tr("hosted.signOut")}
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

export function HostedHostSwitcher({
  hosts,
  activeNodeId,
  onSelectNode,
  compact = false,
  popoverAlign = "right",
}: {
  readonly hosts: ReadonlyArray<HostedHostEntry>;
  readonly activeNodeId: string | null;
  readonly onSelectNode?: (nodeId: string) => void;
  readonly compact?: boolean;
  readonly popoverAlign?: "left" | "right";
}) {
  const tr = useWebT();
  const [open, setOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const sorted = sortHostsOnlineFirst(hosts);
  const active = sorted.find((h) => h.nodeId === activeNodeId) ?? sorted[0] ?? null;
  useHostedPopoverDismiss(open, setOpen, containerRef, triggerRef);

  return (
    <div
      ref={containerRef}
      data-hosted-host-switcher=""
      style={{ position: "relative", display: "inline-flex" }}
    >
      <button
        ref={triggerRef}
        type="button"
        aria-expanded={open}
        aria-haspopup="menu"
        data-hosted-switcher-trigger=""
        onClick={() => setOpen((v) => !v)}
        style={{
          ...PILL_BTN,
          ...(compact ? { minHeight: 44, minWidth: 44, height: "auto", maxWidth: 148, padding: "0 10px" } : {}),
        }}
      >
        <span
          aria-hidden="true"
          style={{
            width: 7,
            height: 7,
            borderRadius: "50%",
            backgroundColor: active?.online ? READY : MUTED,
            flexShrink: 0,
          }}
        />
        <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
          {active?.name ?? tr("hosted.selectHost")}
        </span>
        <ChevronDownIcon size={12} style={{ color: MUTED, flexShrink: 0 }} />
      </button>

      {open ? (
        <div
          role="menu"
          aria-label={tr("hosted.switchHostMenuLabel")}
          data-hosted-switcher-menu=""
          style={popoverPositionStyle(compact, popoverAlign)}
        >
          <div style={{ fontFamily: FONT, fontSize: 12, fontWeight: 600, color: MUTED }}>
            {tr("hosted.switchHostMenuLabel")}
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            {sorted.map((host) => {
              const isCurrent = host.nodeId === active?.nodeId;
              return (
                <button
                  key={host.nodeId}
                  type="button"
                  role="menuitem"
                  aria-current={isCurrent ? "true" : undefined}
                  data-hosted-switch-node={host.nodeId}
                  onClick={() => {
                    if (onSelectNode) onSelectNode(host.nodeId);
                    else selectHostedNode(host.nodeId);
                    setOpen(false);
                  }}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    width: "100%",
                    minHeight: 36,
                    padding: "6px 8px",
                    borderRadius: "calc(var(--radius-control) - 2px)",
                    border: `1px solid ${isCurrent ? INPUT_BORDER : "transparent"}`,
                    backgroundColor: isCurrent ? SURFACE_SUBTLE : "transparent",
                    color: INK,
                    fontFamily: FONT,
                    fontSize: 12,
                    textAlign: "left",
                    cursor: "pointer",
                  }}
                >
                  <span style={{ display: "flex", flexDirection: "column", gap: 1, minWidth: 0 }}>
                    <span style={{ fontWeight: isCurrent ? 600 : 500, color: INK }}>{host.name}</span>
                    <span style={{ fontSize: 12, color: MUTED }}>{host.os}</span>
                  </span>
                  <span
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 5,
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
                        : tr("hosted.hostAsleepAgo", { time: hostedTimeText(host.lastSeenLabel, tr) })}
                    </span>
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      ) : null}
    </div>
  );
}

/** §6.8 Step 4: When primary hub is offline while >=1 secondary fleet host is online. */
export function PrimaryHubOfflineBanner({
  hosts,
  activeNodeId,
  retrying = false,
  onSelectNode,
  onRetry,
}: {
  readonly hosts: ReadonlyArray<HostedHostEntry>;
  readonly activeNodeId: string | null;
  readonly retrying?: boolean;
  readonly onSelectNode?: (nodeId: string) => void;
  readonly onRetry?: () => void;
}) {
  const tr = useWebT();
  const active = hosts.find((h) => h.nodeId === activeNodeId);
  const onlineOthers = sortHostsOnlineFirst(hosts).filter((h) => h.online && h.nodeId !== activeNodeId);
  if (!active || active.online || onlineOthers.length === 0) return null;

  return (
    <div
      role="status"
      data-hosted-primary-offline-banner=""
      style={{
        width: "100%",
        boxSizing: "border-box",
        backgroundColor: SURFACE_SUBTLE,
        borderBottom: `1px solid ${BORDER}`,
        padding: "8px 16px",
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 10,
        flexWrap: "wrap",
      }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        <span style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: INK }}>
          {tr("hosted.primaryOfflinePrompt", { host: active.name })}
        </span>
        {onlineOthers.slice(0, 3).map((host) => (
          <button
            key={host.nodeId}
            type="button"
            data-hosted-failover-btn={host.nodeId}
            onClick={() => (onSelectNode ? onSelectNode(host.nodeId) : selectHostedNode(host.nodeId))}
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              minHeight: 28,
              padding: "3px 10px",
              borderRadius: "calc(var(--radius-control) - 2px)",
              border: `1px solid ${INPUT_BORDER}`,
              backgroundColor: SURFACE,
              color: INK,
              fontFamily: FONT,
              fontSize: 12,
              fontWeight: 500,
              cursor: "pointer",
            }}
          >
            <span aria-hidden="true" style={{ width: 6, height: 6, borderRadius: "50%", backgroundColor: READY }} />
            <span>{host.name}</span>
          </button>
        ))}
      </div>
      <button
        type="button"
        data-hosted-failover-retry=""
        disabled={retrying}
        onClick={() => (onRetry ? onRetry() : retryHostedConnection())}
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: 5,
          minHeight: 28,
          padding: "3px 10px",
          borderRadius: "calc(var(--radius-control) - 2px)",
          border: `1px solid ${INPUT_BORDER}`,
          backgroundColor: SURFACE,
          color: INK,
          fontFamily: FONT,
          fontSize: 12,
          fontWeight: 500,
          cursor: retrying ? "not-allowed" : "pointer",
          opacity: retrying ? 0.6 : 1,
        }}
      >
        <RefreshCwIcon size={12} />
        <span>{tr("authGate.retryConnection")}</span>
      </button>
    </div>
  );
}
