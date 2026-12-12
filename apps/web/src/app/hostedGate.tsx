// Hosted browser origin gates for the workspace: the hosted sign-in snapshot and the full-screen hosted overlays.
import { type ReactNode } from "react";
import { type CloudAccountStoreSnapshot } from "../auth/cloudAccountClient.ts";
import { DEFAULT_HOSTED_AUTH_ORIGIN, signOutHostedAuth, useHostedAuthStore } from "../hosted/hostedAuth.ts";
import { useHostedWorkspaceStore } from "../hosted/hostedRuntime.ts";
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
export function hostedAuthGateSnapshot(isHostedLive: boolean, hostedAuthSnap: ReturnType<typeof useHostedAuthStore>): CloudAccountStoreSnapshot | null {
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

/** The full-screen hosted state that replaces the workspace (tier gate, revoked session, all hosts offline, mobile views), or null. */
export function hostedFullScreenOverlayFor({ hostedTierGated, hostedAuthSnap, hostedSnap, isHostedLive, setAuthGateDismissed, showHostedMobileHandoff, showHostedMobileLite }: {
  hostedTierGated: boolean;
  hostedAuthSnap: ReturnType<typeof useHostedAuthStore>;
  hostedSnap: ReturnType<typeof useHostedWorkspaceStore>;
  isHostedLive: boolean;
  setAuthGateDismissed: (dismissed: boolean) => void;
  showHostedMobileHandoff: boolean;
  showHostedMobileLite: boolean;
}): ReactNode {
  return hostedTierGated
  ? (
    <HostedTierGatedScreen
      activeNodeId={hostedAuthSnap.activeNodeId}
      {...(isHostedLive ? { onSignOut: () => signOutHostedAuth() } : {})}
    />
  )
  : !hostedSnap.active
    ? null
    : hostedSnap.gate === "session_revoked"
      ? (
        <HostedSessionRevokedDialog
          activeNodeId={hostedSnap.activeNodeId}
          onSignInAgain={() => {
            if (isHostedLive) {
              signOutHostedAuth();
            } else {
              setAuthGateDismissed(false);
            }
          }}
        />
      )
      : hostedSnap.gate === "tier_gated"
        ? (
          <HostedTierGatedScreen
            activeNodeId={hostedSnap.activeNodeId}
            {...(isHostedLive ? { onSignOut: () => signOutHostedAuth() } : {})}
          />
        )
        : hostedSnap.gate === "all_offline"
          ? (
            <AllHostsOfflineScreen
              hosts={hostedSnap.hosts}
              retrying={hostedSnap.retrying}
              {...(isHostedLive ? { onSignOut: () => signOutHostedAuth() } : {})}
            />
          )
          : showHostedMobileHandoff
            ? <MobileHandoffBanner activeNodeId={hostedSnap.activeNodeId} />
            : showHostedMobileLite
              ? (
                <MobileLiteWorkspace
                  path={hostedSnap.path}
                  relayHost={hostedSnap.relayHost}
                  activeNodeId={hostedSnap.activeNodeId}
                  hosts={hostedSnap.hosts}
                  threads={hostedSnap.liteThreads}
                  approvals={hostedSnap.liteApprovals}
                />
              )
              : null;
}
