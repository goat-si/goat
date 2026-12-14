import type { ReactNode } from "react";
import { useShallow } from "zustand/react/shallow";
import { signOutHostedAuth, useHostedAuthStore } from "../hosted/hostedAuth.ts";
import { isHostedBrowserOrigin, useHostedWorkspaceStore } from "../hosted/hostedRuntime.ts";
import { HostedTempSessionBanner } from "../hosted/HostedTempSessionBanner.tsx";
import { HostedConnectionPill, HostedHostSwitcher, HostedUpdatePill, PrimaryHubOfflineBanner } from "../hosted/HostedConnectionPill.tsx";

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
