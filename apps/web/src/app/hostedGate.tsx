// Hosted browser origin gates for the workspace: the hosted sign-in snapshot and the full-screen hosted overlays.
import { type ReactNode } from "react";
import { useShallow } from "zustand/react/shallow";
import { type CloudAccountStoreSnapshot } from "../auth/cloudAccountClient.ts";
import { DEFAULT_HOSTED_AUTH_ORIGIN, type HostedAuthSnapshot, signOutHostedAuth, useHostedAuthStore } from "../hosted/hostedAuth.ts";
import { isHostedBrowserOrigin, useHostedWorkspaceStore } from "../hosted/hostedRuntime.ts";
import { HostedConnectionPill, HostedHostSwitcher, HostedUpdatePill, PrimaryHubOfflineBanner } from "../hosted/HostedConnectionPill.tsx";
import { HostedTempSessionBanner } from "../hosted/HostedTempSessionBanner.tsx";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";

// P14-4a: the hosted full-screen views are their own chunks; only a hosted browser origin (or a hosted ?fake= scene)
// shows them, so a desktop or ?host= page never downloads them. main.tsx preloads them on that origin: they show only
// after the hosted sign-in and session answered over the network, by when their chunks are there. One that did not load
// says so in its place with a retry.
const hostedScreens = () => import("../hosted/AllHostsOfflineScreen.tsx");
const failed = { failed: DeferredLoadFailedNotice };
const AllHostsOfflineScreen = deferredSurface(() => hostedScreens().then((m) => m.AllHostsOfflineScreen), failed);
const HostedSessionRevokedDialog = deferredSurface(() => hostedScreens().then((m) => m.HostedSessionRevokedDialog), failed);
const HostedTierGatedScreen = deferredSurface(() => hostedScreens().then((m) => m.HostedTierGatedScreen), failed);
const MobileHandoffBanner = deferredSurface(() => import("../hosted/MobileHandoffBanner.tsx").then((m) => m.MobileHandoffBanner), failed);
const MobileLiteWorkspace = deferredSurface(() => import("../hosted/MobileLiteWorkspace.tsx").then((m) => m.MobileLiteWorkspace), failed);
const HOSTED_VIEWS = [AllHostsOfflineScreen, HostedSessionRevokedDialog, HostedTierGatedScreen, MobileHandoffBanner, MobileLiteWorkspace];

/** Fetches every hosted full-screen view; resolves once each renders without waiting. */
export async function preloadHostedViews(): Promise<void> {
  await Promise.all(HOSTED_VIEWS.map((view) => view.preload()));
}

/** The cloud sign-in gate a hosted browser origin shows while its hosted session is loading or signed out (null otherwise). */
export function hostedAuthGateSnapshot(isHostedLive: boolean, hostedAuthSnap: Pick<HostedAuthSnapshot, "status" | "error">): CloudAccountStoreSnapshot | null {
  return !isHostedLive
  ? null
  : hostedAuthSnap.status === "loading"
    ? {
        phase: "loading",
        data: null,
        error: null,
        pendingLogin: null,
        loginExpired: false,
        loginError: null,
        busyAction: null,
        nowMs: Date.now(),
        fakeMode: null,
        skippedLocal: false,
      }
    : hostedAuthSnap.status === "unauthenticated" || hostedAuthSnap.status === "idle"
      ? {
          phase: "ready",
          data: {
            authenticated: false,
            authGateRequired: true,
            status: "anonymous",
            loginUrl: DEFAULT_HOSTED_AUTH_ORIGIN,
            providers: { google: "enabled", github: "disabled" },
            account: null,
            earlyAccess: null,
          },
          error: null,
          pendingLogin: null,
          loginExpired: false,
          loginError: hostedAuthSnap.error,
          busyAction: null,
          nowMs: Date.now(),
          fakeMode: null,
          skippedLocal: false,
        }
      : null;
}

/** The full-screen hosted state that replaces the workspace (tier gate, revoked session, all hosts offline, mobile views). */
export type HostedFullScreenOverlayKind = "auth_tier_gated" | "session_revoked" | "tier_gated" | "all_offline" | "mobile_handoff" | "mobile_lite";

/** Which full-screen hosted state replaces the workspace, or null: decided from the gate fields alone. */
export function hostedFullScreenOverlayKind({ hostedTierGated, active, gate, showHostedMobileHandoff, showHostedMobileLite }: {
  hostedTierGated: boolean;
  active: boolean;
  gate: string;
  showHostedMobileHandoff: boolean;
  showHostedMobileLite: boolean;
}): HostedFullScreenOverlayKind | null {
  return hostedTierGated ? "auth_tier_gated"
    : !active ? null
    : gate === "session_revoked" ? "session_revoked"
    : gate === "tier_gated" ? "tier_gated"
    : gate === "all_offline" ? "all_offline"
    : showHostedMobileHandoff ? "mobile_handoff"
    : showHostedMobileLite ? "mobile_lite"
    : null;
}

/** The full-screen hosted view of one kind, reading the hosted snapshot fields it shows. */
export function HostedFullScreenOverlay({ kind, isHostedLive, setAuthGateDismissed }: {
  kind: HostedFullScreenOverlayKind;
  isHostedLive: boolean;
  setAuthGateDismissed: (dismissed: boolean) => void;
}) {
  const authNodeId = useHostedAuthStore((snapshot) => snapshot.activeNodeId);
  const hosted = useHostedWorkspaceStore(useShallow((snapshot) => ({
    activeNodeId: snapshot.activeNodeId,
    hosts: snapshot.hosts,
    retrying: snapshot.retrying,
    path: snapshot.path,
    relayHost: snapshot.relayHost,
    liteThreads: snapshot.liteThreads,
    liteApprovals: snapshot.liteApprovals,
  })));
  const signOut = isHostedLive ? { onSignOut: () => signOutHostedAuth() } : {};
  switch (kind) {
    case "auth_tier_gated":
      return <HostedTierGatedScreen activeNodeId={authNodeId} {...signOut} />;
    case "session_revoked":
      return (
        <HostedSessionRevokedDialog
          activeNodeId={hosted.activeNodeId}
          onSignInAgain={() => {
            if (isHostedLive) {
              signOutHostedAuth();
            } else {
              setAuthGateDismissed(false);
            }
          }}
        />
      );
    case "tier_gated":
      return <HostedTierGatedScreen activeNodeId={hosted.activeNodeId} {...signOut} />;
    case "all_offline":
      return <AllHostsOfflineScreen hosts={hosted.hosts} retrying={hosted.retrying} {...signOut} />;
    case "mobile_handoff":
      return <MobileHandoffBanner activeNodeId={hosted.activeNodeId} />;
    case "mobile_lite":
      return (
        <MobileLiteWorkspace
          path={hosted.path}
          relayHost={hosted.relayHost}
          activeNodeId={hosted.activeNodeId}
          hosts={hosted.hosts}
          threads={hosted.liteThreads}
          approvals={hosted.liteApprovals}
        />
      );
  }
}

/** The hosted top-bar cluster before a mode's own actions: update pill, host switcher and connection pill. */
export function HostedTopBarActions({ actions }: { actions: ReactNode }) {
  const bar = useHostedWorkspaceStore(useShallow((snapshot) => ({
    hosts: snapshot.hosts,
    activeNodeId: snapshot.activeNodeId,
    path: snapshot.path,
    relayHost: snapshot.relayHost,
    fakeScene: snapshot.fakeScene,
  })));
  const canSignOutHosted = isHostedBrowserOrigin() && bar.fakeScene === null;
  return (
    <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
      <HostedUpdatePill />
      <HostedHostSwitcher hosts={bar.hosts} activeNodeId={bar.activeNodeId} />
      <HostedConnectionPill
        path={bar.path}
        relayHost={bar.relayHost}
        activeNodeId={bar.activeNodeId}
        {...(canSignOutHosted ? { onSignOut: () => signOutHostedAuth() } : {})}
      />
      {actions}
    </div>
  );
}

/** The primary-hub-offline banner of a ready hosted session, reading the hosts it lists. */
export function HostedPrimaryHubOfflineBanner() {
  const hub = useHostedWorkspaceStore(useShallow((snapshot) => ({ hosts: snapshot.hosts, activeNodeId: snapshot.activeNodeId, retrying: snapshot.retrying })));
  return <PrimaryHubOfflineBanner hosts={hub.hosts} activeNodeId={hub.activeNodeId} retrying={hub.retrying} />;
}

/** The temporary web session countdown; the hosted auth clock (nowMs) re-renders this banner, not the workspace. */
export function HostedTempSessionCountdown({ expiresAtMs, fallbackNowMs }: { expiresAtMs: number; fallbackNowMs: number }) {
  const nowMs = useHostedAuthStore((snapshot) => snapshot.nowMs);
  return <HostedTempSessionBanner expiresAtMs={expiresAtMs} nowMs={nowMs ?? fallbackNowMs} onEndSession={() => signOutHostedAuth()} />;
}
