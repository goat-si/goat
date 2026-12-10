// Hosted browser origin gates for the workspace: the hosted sign-in snapshot and the full-screen hosted overlays.
import { type ReactNode } from "react";
import { type CloudAccountStoreSnapshot } from "../auth/cloudAccountClient.ts";
import { DEFAULT_HOSTED_AUTH_ORIGIN, signOutHostedAuth, useHostedAuthStore } from "../hosted/hostedAuth.ts";
import { useHostedWorkspaceStore } from "../hosted/hostedRuntime.ts";
import { AllHostsOfflineScreen, HostedSessionRevokedDialog, HostedTierGatedScreen } from "../hosted/AllHostsOfflineScreen.tsx";
import { MobileHandoffBanner } from "../hosted/MobileHandoffBanner.tsx";
import { MobileLiteWorkspace } from "../hosted/MobileLiteWorkspace.tsx";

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
