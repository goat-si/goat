import { EnvironmentId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import type { WorkspaceState } from "../../state/workspaceModel";
import {
  hubFailoverStatusPresentation,
  QUIET_RESUME_MS,
  standbyHubRecovery,
  SYNC_STATUS_DELAY_MS,
  workspaceConnectionStatusPresentation,
} from "./workspace-connection-status";

describe("hub failover status line", () => {
  const PRO = EnvironmentId.make("macbook-pro");
  const STUDIO = EnvironmentId.make("mac-studio");
  const machines = (studioState: string) => [
    { environmentId: PRO, environmentLabel: "MacBook Pro", connectionState: "available" },
    { environmentId: STUDIO, environmentLabel: "Mac Studio ", connectionState: studioState },
  ];
  const failedOver = { failedOver: true, activeHubId: STUDIO, preferredHubId: PRO };

  it("names the standby Hub and the offline hub once the standby is connected", () => {
    expect(hubFailoverStatusPresentation(failedOver, machines("connected"))).toEqual({
      label: "Standby Hub Mac Studio · MacBook Pro offline",
      showsProgress: false,
      kind: "failover",
      delayMs: QUIET_RESUME_MS,
      failover: { via: "Mac Studio", offline: "MacBook Pro", recovery: "offline" },
    });
  });

  it("reports the preferred hub's recovery: checking while it is dialed or probed, back once connected", () => {
    const withPro = (proState: string) => [
      { environmentId: PRO, environmentLabel: "MacBook Pro", connectionState: proState },
      { environmentId: STUDIO, environmentLabel: "Mac Studio", connectionState: "connected" },
    ];
    const probing = { ...failedOver, failbackProbeId: PRO };
    expect(hubFailoverStatusPresentation(failedOver, withPro("reconnecting"))?.failover).toEqual({
      via: "Mac Studio",
      offline: "MacBook Pro",
      recovery: "checking",
    });
    expect(hubFailoverStatusPresentation(probing, withPro("error"))?.label).toBe(
      "Standby Hub Mac Studio · checking MacBook Pro",
    );
    expect(hubFailoverStatusPresentation(probing, withPro("connected"))?.label).toBe(
      "Standby Hub Mac Studio · MacBook Pro is back",
    );
    expect(standbyHubRecovery("connected", false)).toBe("back");
    expect(standbyHubRecovery("available", true)).toBe("checking");
    expect(standbyHubRecovery("error", false)).toBe("offline");
  });

  it("stays quiet on the preferred hub and while the standby is still dialing", () => {
    expect(
      hubFailoverStatusPresentation(
        { failedOver: false, activeHubId: PRO, preferredHubId: PRO },
        machines("connected"),
      ),
    ).toBeNull();
    expect(hubFailoverStatusPresentation(failedOver, machines("connecting"))).toBeNull();
  });

  it("leaves out a preferred hub this phone no longer lists", () => {
    expect(
      hubFailoverStatusPresentation(failedOver, machines("connected").slice(1))?.label,
    ).toBe("Standby Hub Mac Studio");
  });
});

function workspaceState(overrides: Partial<WorkspaceState> = {}): WorkspaceState {
  return {
    isLoadingConnections: false,
    hasConnections: true,
    hasLoadedShellSnapshot: true,
    hasPendingShellSnapshot: false,
    hasSyncingConnectedEnvironment: false,
    hasReadyEnvironment: true,
    hasConnectingEnvironment: false,
    connectingEnvironments: [],
    connectionState: "connected",
    connectionError: null,
    shellSnapshotError: null,
    networkStatus: "online",
    ...overrides,
  };
}

describe("workspace connection status (focused/Hub ambient pill)", () => {
  it.each([
    ["reconnecting", "Could not reach sleeping laptop"],
    ["error", "Could not reach sleeping laptop"],
  ] as const)(
    "keeps the navbar quiet while a secondary environment is %s (%s)",
    (connectionState, connectionError) => {
      const state = workspaceState({
        hasConnectingEnvironment: connectionState !== "error",
        hasPendingShellSnapshot: true,
        connectionError,
        connectingEnvironments:
          connectionState === "error"
            ? []
            : [
                {
                  environmentId: "environment-2" as never,
                  environmentLabel: "Sleeping laptop",
                  displayUrl: "",
                  isRelayManaged: false,
                  isEnabled: true,
                  connectionState,
                  connectionError,
                  connectionErrorTraceId: null,
                },
              ],
      });

      expect(workspaceConnectionStatusPresentation(state)).toBeNull();
    },
  );

  it("shows subtle non-blocking Syncing… strip after 800ms during primary shell catch-up", () => {
    const state = workspaceState({
      hasSyncingConnectedEnvironment: true,
      hasPendingShellSnapshot: true,
      hasConnectingEnvironment: true,
      connectionError: "Could not reach sleeping laptop",
      connectingEnvironments: [
        {
          environmentId: "environment-2" as never,
          environmentLabel: "Sleeping laptop",
          displayUrl: "",
          isRelayManaged: false,
          isEnabled: true,
          connectionState: "reconnecting",
          connectionError: "Could not reach sleeping laptop",
          connectionErrorTraceId: null,
        },
      ],
    });

    expect(workspaceConnectionStatusPresentation(state)).toEqual({
      label: "Syncing…",
      showsProgress: false,
      kind: "syncing",
      delayMs: SYNC_STATUS_DELAY_MS,
    });
  });

  it("never emits 'Reconnecting N environments' and holds degraded ambient pill for QUIET_RESUME_MS = 5000ms", () => {
    const connecting = Array.from({ length: 29 }, (_, index) => ({
      environmentId: `host-${index}` as never,
      environmentLabel: `Host ${index}`,
      displayUrl: "",
      isRelayManaged: false,
      isEnabled: true,
      connectionState: "reconnecting" as const,
      connectionError: null,
      connectionErrorTraceId: null,
    }));

    const degraded = workspaceConnectionStatusPresentation(
      workspaceState({
        hasReadyEnvironment: false,
        hasConnectingEnvironment: true,
        connectingEnvironments: connecting,
        connectionState: "reconnecting",
      }),
    );

    expect(degraded).toEqual({
      label: "Reconnecting hub…",
      showsProgress: false,
      kind: "degraded",
      delayMs: QUIET_RESUME_MS,
    });
    expect(degraded?.label).not.toContain("29 environments");
    expect(degraded?.label).not.toContain("...");
    expect(QUIET_RESUME_MS).toBe(5_000);
  });

  it("uses QUIET_RESUME_MS when offline", () => {
    const offline = workspaceConnectionStatusPresentation(
      workspaceState({
        networkStatus: "offline",
        hasReadyEnvironment: false,
        connectionState: "offline",
      }),
    );

    expect(offline).toEqual({
      label: "Offline",
      showsProgress: false,
      kind: "degraded",
      delayMs: QUIET_RESUME_MS,
    });
  });

  it("uses 'Reconnecting…' and 'Machine unreachable' when a focused non-Hub machine is degraded", () => {
    const hubId = EnvironmentId.make("hub-home");
    const gpuId = EnvironmentId.make("gpu-box");
    const workerId = EnvironmentId.make("worker-2");

    const reconnectingNonHub = workspaceConnectionStatusPresentation(
      workspaceState({
        hasReadyEnvironment: false,
        hasConnectingEnvironment: true,
        connectingEnvironments: [
          {
            environmentId: gpuId,
            environmentLabel: "GPU Box",
            displayUrl: "",
            isRelayManaged: false,
            isEnabled: true,
            connectionState: "reconnecting",
            connectionError: null,
            connectionErrorTraceId: null,
          },
          {
            environmentId: workerId,
            environmentLabel: "Worker 2",
            displayUrl: "",
            isRelayManaged: false,
            isEnabled: true,
            connectionState: "reconnecting",
            connectionError: null,
            connectionErrorTraceId: null,
          },
        ],
        connectionState: "reconnecting",
      }),
      { hubEnvironmentId: hubId, focusedEnvironmentId: gpuId },
    );

    expect(reconnectingNonHub).toEqual({
      label: "Reconnecting…",
      showsProgress: false,
      kind: "degraded",
      delayMs: QUIET_RESUME_MS,
    });

    const unreachableNonHub = workspaceConnectionStatusPresentation(
      workspaceState({
        hasReadyEnvironment: false,
        hasConnectingEnvironment: false,
        connectingEnvironments: [],
        connectionState: "error",
        connectionError: "Connection refused",
      }),
      { hubEnvironmentId: hubId, focusedEnvironmentId: gpuId },
    );

    expect(unreachableNonHub).toEqual({
      label: "Machine unreachable",
      showsProgress: false,
      kind: "degraded",
      delayMs: QUIET_RESUME_MS,
    });

    // When the Hub itself is focused/degraded, keep Hub-specific copy.
    const unreachableHub = workspaceConnectionStatusPresentation(
      workspaceState({
        hasReadyEnvironment: false,
        hasConnectingEnvironment: false,
        connectingEnvironments: [],
        connectionState: "error",
        connectionError: "Connection refused",
      }),
      { hubEnvironmentId: hubId, focusedEnvironmentId: hubId },
    );

    expect(unreachableHub).toEqual({
      label: "Hub unreachable",
      showsProgress: false,
      kind: "degraded",
      delayMs: QUIET_RESUME_MS,
    });
  });
});
