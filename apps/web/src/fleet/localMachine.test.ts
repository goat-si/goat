import { describe, expect, it } from "vitest";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { findLocalFleetMachine } from "./localMachine.ts";

function makeMachine(
  nodeId: string,
  name: string,
  overrides: {
    readonly path?: FleetMachine["status"]["path"];
    readonly directRoute?: FleetMachine["status"]["directRoute"];
    readonly lastSeenAt?: string | null;
    readonly cached?: boolean | null;
    readonly extraMachine?: Record<string, unknown>;
    readonly extraStatus?: Record<string, unknown>;
    readonly extraRef?: Record<string, unknown>;
  } = {},
): FleetMachine {
  return {
    status: {
      machine: {
        nodeId,
        name,
        ...(overrides.extraRef ?? {}),
      },
      state: "online",
      path: overrides.path ?? null,
      directRoute: overrides.directRoute ?? null,
      lastSeenAt: overrides.lastSeenAt === undefined ? null : overrides.lastSeenAt,
      version: "2.1.0",
      ...(overrides.extraStatus ?? {}),
    },
    sample: null,
    cached: overrides.cached ?? null,
    ...(overrides.extraMachine ?? {}),
  } as unknown as FleetMachine;
}

describe("findLocalFleetMachine", () => {
  it("returns null for null or empty snapshots", () => {
    expect(findLocalFleetMachine(null)).toBeNull();
    expect(findLocalFleetMachine({ machines: [] })).toBeNull();
  });

  it("picks the local machine at a non-zero index when a remote peer is at index 0", () => {
    const remote = makeMachine("node-remote", "Build Mac", {
      path: "direct",
      lastSeenAt: "2026-12-01T12:00:00.000Z",
    });
    const local = makeMachine("node-local", "Mac Studio", {
      path: null,
      directRoute: null,
      lastSeenAt: null,
      cached: null,
    });

    const found = findLocalFleetMachine({ machines: [remote, local] });
    expect(found?.status.machine.nodeId).toBe("node-local");
    expect(found?.status.machine.name).toBe("Mac Studio");
  });

  it("prefers a local candidate with lastSeenAt == null when multiple machines lack a remote path", () => {
    const olderWithTimestamp = makeMachine("node-seen", "Older Entry", {
      lastSeenAt: "2026-12-01T11:55:00.000Z",
    });
    const thisDevice = makeMachine("node-self", "This MacBook", {
      lastSeenAt: null,
    });

    const found = findLocalFleetMachine({ machines: [olderWithTimestamp, thisDevice] });
    expect(found?.status.machine.nodeId).toBe("node-self");
  });

  it("never misidentifies offline, switched-off, or unprobed remote peers (enabled != null) sorting before this_device in fleet_summary", () => {
    const unprobedRemote = makeMachine("aaa-remote-unprobed", "Offline Peer", {
      path: null,
      directRoute: null,
      lastSeenAt: null,
      extraStatus: { state: "offline", enabled: true },
    });
    const switchedOffRemote = makeMachine("aab-remote-off", "Switched Off Peer", {
      path: null,
      directRoute: null,
      lastSeenAt: null,
      extraStatus: { state: "offline", enabled: false },
    });
    const thisDevice = makeMachine("zzz-local-studio", "Mac Studio", {
      path: null,
      directRoute: null,
      lastSeenAt: null,
    });

    const found = findLocalFleetMachine({ machines: [unprobedRemote, switchedOffRemote, thisDevice] });
    expect(found?.status.machine.nodeId).toBe("zzz-local-studio");
    expect(found?.status.machine.name).toBe("Mac Studio");

    // Remote-only snapshot with unprobed peers returns null rather than claiming a remote peer is local.
    expect(findLocalFleetMachine({ machines: [unprobedRemote, switchedOffRemote] })).toBeNull();
  });

  it("honors snapshot-level explicit localMachineId, localNodeId, and currentMachineId", () => {
    const first = makeMachine("node-1", "First");
    const second = makeMachine("node-2", "Second", { path: "relay" });

    const byLocalMachineId = {
      machines: [first, second],
      localMachineId: "node-2",
    } as unknown as FleetSnapshot;
    expect(findLocalFleetMachine(byLocalMachineId)?.status.machine.nodeId).toBe("node-2");

    const byLocalNodeId = {
      machines: [first, second],
      localNodeId: "node-2",
    } as unknown as FleetSnapshot;
    expect(findLocalFleetMachine(byLocalNodeId)?.status.machine.nodeId).toBe("node-2");

    const byCurrentMachineId = {
      machines: [first, second],
      currentMachineId: "node-2",
    } as unknown as FleetSnapshot;
    expect(findLocalFleetMachine(byCurrentMachineId)?.status.machine.nodeId).toBe("node-2");

    const missingExplicitId = {
      machines: [first, second],
      localMachineId: "node-missing",
    } as unknown as FleetSnapshot;
    expect(findLocalFleetMachine(missingExplicitId)).toBeNull();
  });

  it("honors explicit per-machine isLocal/local flags on machine, status, or machine ref", () => {
    const m1 = makeMachine("node-1", "Remote Peer", { path: "direct" });
    const m2 = makeMachine("node-2", "Flagged Machine", {
      path: "relay",
      extraMachine: { isLocal: true },
    });
    expect(findLocalFleetMachine({ machines: [m1, m2] })?.status.machine.nodeId).toBe("node-2");

    const m3 = makeMachine("node-3", "Status Local", {
      path: "direct",
      extraStatus: { local: true },
    });
    expect(findLocalFleetMachine({ machines: [m1, m3] })?.status.machine.nodeId).toBe("node-3");

    const m4 = makeMachine("node-4", "Ref Local", {
      path: "direct",
      extraRef: { isLocal: true },
    });
    expect(findLocalFleetMachine({ machines: [m1, m4] })?.status.machine.nodeId).toBe("node-4");
  });

  it("returns null for remote-only, cached-only, directRoute-only, or explicitly non-local snapshots", () => {
    const directPeer = makeMachine("node-remote-1", "Direct Peer", { path: "direct" });
    const relayPeer = makeMachine("node-remote-2", "Relay Peer", { path: "relay" });
    const directRoutePeer = makeMachine("node-remote-3", "Routed Peer", {
      directRoute: { kind: "lan", address: "10.0.0.5:4193" } as unknown as FleetMachine["status"]["directRoute"],
    });
    const cachedPeer = makeMachine("node-cached", "Cached Peer", { cached: true });
    const explicitNonLocal = makeMachine("node-nonlocal", "Non-local", {
      extraMachine: { isLocal: false },
    });

    expect(
      findLocalFleetMachine({
        machines: [directPeer, relayPeer, directRoutePeer, cachedPeer, explicitNonLocal],
      }),
    ).toBeNull();
  });
});
