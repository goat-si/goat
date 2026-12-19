// @vitest-environment jsdom
import type { MobileFleetSnapshot } from "@goat2/client/fleet-interest";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => {
  const listeners = new Set<() => void>();
  return {
    listeners,
    snapshots: [] as MobileFleetSnapshot[],
    workspaceEnvironments: [] as Array<{
      readonly environmentId: string;
      readonly connectionState: string;
      readonly isEnabled?: boolean;
    }>,
    emit: () => {
      for (const listener of listeners) listener();
    },
  };
});

vi.mock("@goat2/client/fleet-interest", () => ({
  getMobileFleetSnapshots: () => mocks.snapshots,
  subscribeMobileFleetSnapshots: (listener: () => void) => {
    mocks.listeners.add(listener);
    return () => {
      mocks.listeners.delete(listener);
    };
  },
}));

vi.mock("./workspace", () => ({
  useWorkspaceState: () => ({ environments: mocks.workspaceEnvironments }),
}));

const { computeFleetMachineCounts, useFleetMachineCounts } = await import(
  "./use-fleet-machine-counts"
);
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function makeSnapshot(
  environmentId: string,
  localNodeId: string,
  peers: Array<{
    readonly nodeId: string;
    readonly state: "online" | "offline";
    readonly hidden?: boolean;
    readonly enabled?: boolean;
  }>,
): MobileFleetSnapshot {
  return {
    environmentId,
    localNodeId,
    machines: [
      {
        status: {
          machine: { nodeId: localNodeId, name: "Hub" },
          state: "online",
        },
      },
      ...peers.map((peer) => ({
        status: {
          machine: { nodeId: peer.nodeId, name: peer.nodeId },
          state: peer.state,
          ...(peer.hidden ? { hidden: true } : {}),
          ...(peer.enabled !== undefined ? { enabled: peer.enabled } : {}),
        },
      })),
    ],
  } as unknown as MobileFleetSnapshot;
}

describe("use-fleet-machine-counts", () => {
  beforeEach(() => {
    mocks.listeners.clear();
    mocks.snapshots = [];
    mocks.workspaceEnvironments = [];
  });

  it("separates direct paired host counts from relayed fleet machine counts", () => {
    const counts = computeFleetMachineCounts(
      [{ environmentId: "env-hub", connectionState: "connected", isEnabled: true }],
      [
        makeSnapshot("env-hub", "node-hub", [
          ...Array.from({ length: 18 }, (_, i) => ({
            nodeId: `peer-online-${i}`,
            state: "online" as const,
          })),
          { nodeId: "peer-offline", state: "offline" },
          { nodeId: "peer-switched-off", state: "online", enabled: false },
          { nodeId: "peer-hidden", state: "online", hidden: true },
        ]),
      ],
    );

    expect(counts).toEqual({
      pairedTotal: 1,
      pairedOnline: 1,
      fleetTotal: 21,
      fleetOnline: 19,
    });
  });

  it("treats disabled paired transports and their relayed peers as not online", () => {
    const counts = computeFleetMachineCounts(
      [{ environmentId: "env-hub", connectionState: "connected", isEnabled: false }],
      [makeSnapshot("env-hub", "node-hub", [{ nodeId: "peer-1", state: "online" }])],
    );

    expect(counts).toEqual({
      pairedTotal: 1,
      pairedOnline: 0,
      fleetTotal: 2,
      fleetOnline: 0,
    });
  });

  it("subscribes to fleet snapshots only while visible", () => {
    mocks.workspaceEnvironments = [
      { environmentId: "env-hub", connectionState: "connected", isEnabled: true },
    ];
    mocks.snapshots = [
      makeSnapshot("env-hub", "node-hub", [{ nodeId: "peer-1", state: "online" }]),
    ];

    let latest = { pairedTotal: 0, pairedOnline: 0, fleetTotal: 0, fleetOnline: 0 };
    function Probe(props: { readonly visible: boolean }) {
      latest = useFleetMachineCounts({ visible: props.visible });
      return null;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      act(() => root.render(<Probe visible={false} />));
      expect(mocks.listeners.size).toBe(0);
      expect(latest.fleetTotal).toBe(2);

      act(() => root.render(<Probe visible />));
      expect(mocks.listeners.size).toBe(1);

      act(() => {
        mocks.snapshots = [
          makeSnapshot("env-hub", "node-hub", [
            { nodeId: "peer-1", state: "online" },
            { nodeId: "peer-2", state: "offline" },
          ]),
        ];
        mocks.emit();
      });
      expect(latest).toEqual({
        pairedTotal: 1,
        pairedOnline: 1,
        fleetTotal: 3,
        fleetOnline: 2,
      });
    } finally {
      act(() => root.unmount());
    }
  });
});
