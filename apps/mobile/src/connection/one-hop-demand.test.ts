import { EnvironmentId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import { resolveMobileMaxConcurrentConnections } from "./governor-instance";
import { HUB_FAILBACK_STABLE_MS, HUB_FAILOVER_GRACE_MS } from "./hubFailover";
import {
  bootEntryHostId,
  createMobileOneHopDemand,
  isMobileOneHopDemandEnabled,
  orderEntryCandidates,
  orderTargetsForEntryHost,
} from "./one-hop-demand";

const id = (name: string) => EnvironmentId.make(name);
const [a, b, c, d] = [id("a"), id("b"), id("c"), id("d")];

function manualTimers() {
  const pending = new Map<number, () => void>();
  let next = 0;
  return {
    setTimer: (callback: () => void) => {
      next += 1;
      pending.set(next, callback);
      return next;
    },
    clearTimer: (handle: unknown) => {
      pending.delete(handle as number);
    },
    fireAll: () => {
      const callbacks = [...pending.values()];
      pending.clear();
      for (const callback of callbacks) callback();
    },
    pendingCount: () => pending.size,
  };
}

describe("1-hop switches", () => {
  it("is on by default and only EXPO_PUBLIC_GOAT_MOBILE_ONE_HOP=0 turns it off", () => {
    expect(isMobileOneHopDemandEnabled({})).toBe(true);
    expect(isMobileOneHopDemandEnabled({ EXPO_PUBLIC_GOAT_MOBILE_ONE_HOP: "1" })).toBe(true);
    expect(isMobileOneHopDemandEnabled({ EXPO_PUBLIC_GOAT_MOBILE_ONE_HOP: "0" })).toBe(false);
  });

  it("gates the registry unless both the 1-hop and the hybrid cap switches are off", () => {
    expect(resolveMobileMaxConcurrentConnections()).toBe(2);
    expect(resolveMobileMaxConcurrentConnections(false, true)).toBe(2);
    expect(resolveMobileMaxConcurrentConnections(true, false)).toBe(2);
    expect(resolveMobileMaxConcurrentConnections(false, false)).toBeUndefined();
  });
});

describe("entry host selection", () => {
  it("prefers Home, then the last active entry, then the shell home, then catalog order", () => {
    expect(
      orderEntryCandidates({
        eligibleIds: [a, b, c, d],
        configuredHomeId: c,
        lastActiveEntryId: b,
        fallbackHomeId: a,
      }),
    ).toEqual([c, b, a, d]);
    // A switched-off Home is skipped: the most recently active entry host leads.
    expect(
      orderEntryCandidates({
        eligibleIds: [a, b, d],
        configuredHomeId: c,
        lastActiveEntryId: d,
        fallbackHomeId: a,
      }),
    ).toEqual([d, a, b]);
  });

  it("fails over after the grace, remembers the connected entry, fails back, and restarts at a new Home", () => {
    const written: Array<EnvironmentId> = [];
    let home: EnvironmentId | null = a;
    const demand = createMobileOneHopDemand({
      readConfiguredHome: () => home,
      readLastActiveEntry: () => null,
      writeLastActiveEntry: (environmentId) => written.push(environmentId),
    });
    let changes = 0;
    demand.subscribe(() => {
      changes += 1;
    });
    const online = { desired: true, network: "online" as const };
    expect(demand.selectEntry([a, b, c], 0)).toBe(a);
    demand.reportEntryState(a, { ...online, phase: "connected" }, 0);
    expect(written).toEqual([a]);
    demand.reportEntryState(a, { ...online, phase: "blocked" }, 1_000);
    demand.tick(1_000 + HUB_FAILOVER_GRACE_MS - 1);
    expect(demand.selectEntry([a, b, c], 1_000 + HUB_FAILOVER_GRACE_MS - 1)).toBe(a);
    const before = changes;
    expect(demand.nextDeadlineMs(1_000)).toBe(1_000 + HUB_FAILOVER_GRACE_MS);
    demand.tick(1_000 + HUB_FAILOVER_GRACE_MS);
    expect(changes).toBe(before + 1);
    expect(demand.selectEntry([a, b, c], 1_000 + HUB_FAILOVER_GRACE_MS)).toBe(b);
    expect(demand.hubFailover()).toMatchObject({
      preferredHubId: a,
      activeHubId: b,
      failedOver: true,
      failoverReason: "preferred-unreachable",
    });
    // Failover reads the entry host and the preferred hub, nothing else.
    expect(demand.watchedEntryIds()).toEqual([b, a]);
    demand.reportEntryState(b, { ...online, phase: "connected" }, 12_000);
    expect(written).toEqual([a, b]);
    // Back online: failure marks clear, but the healthy failover host stays the entry.
    demand.resetEntryFailures(13_000);
    expect(demand.selectEntry([a, b, c], 13_000)).toBe(b);
    // The standby connecting does not make it the preferred hub: Home comes back once stable.
    demand.reportEntryState(a, { ...online, phase: "connected" }, 20_000);
    demand.tick(20_000 + HUB_FAILBACK_STABLE_MS);
    expect(demand.selectEntry([a, b, c], 20_000 + HUB_FAILBACK_STABLE_MS)).toBe(a);
    expect(demand.hubFailover().failedOver).toBe(false);
    expect(demand.watchedEntryIds()).toEqual([a]);
    home = c;
    demand.setHome(c);
    expect(demand.selectEntry([a, b, c], 40_000)).toBe(c);
  });

  it("boots on the stored hub when it is on, else on the last active entry", () => {
    expect(bootEntryHostId([], b, c)).toBe(b);
    expect(bootEntryHostId([b], b, c)).toBe(c);
    expect(bootEntryHostId([c], null, c)).toBe(null);
    const targets = [a, b, b, c].map((environmentId, index) => ({ environmentId, index }));
    expect(orderTargetsForEntryHost(targets, b).map((target) => target.index)).toEqual([1, 2, 0, 3]);
    expect(orderTargetsForEntryHost(targets, d)).toBe(targets);
  });
});

describe("on-demand peer", () => {
  it("Bots wants no peer; Threads dials the persisted focus; leaving lingers, then releases", () => {
    const timers = manualTimers();
    const demand = createMobileOneHopDemand({ ...timers, readFocusedMachine: () => c });
    expect(demand.activePeer()).toBeNull();
    demand.setSurface({ tab: "inbox" });
    demand.setSurface({ tab: "library" });
    expect(demand.activePeer()).toBeNull();
    demand.setSurface({ tab: "threads" });
    expect(demand.activePeer()).toEqual({ environmentId: c, nodeId: null });
    // Settings over Threads is not Threads.
    demand.setSurface({ settingsOpen: true });
    expect(timers.pendingCount()).toBe(1);
    demand.setSurface({ settingsOpen: false });
    expect(timers.pendingCount()).toBe(0);
    demand.setSurface({ tab: "bots" });
    expect(demand.activePeer()).toEqual({ environmentId: c, nodeId: null });
    timers.fireAll();
    expect(demand.activePeer()).toBeNull();
    // Returning to Threads dials the same focus again (no focus change event needed).
    demand.setSurface({ tab: "threads" });
    expect(demand.activePeer()).toEqual({ environmentId: c, nodeId: null });
  });

  it("a machine screen wins over the Threads focus and an explicit null releases at once", () => {
    const timers = manualTimers();
    const demand = createMobileOneHopDemand({ ...timers });
    demand.setSurface({ tab: "threads" });
    expect(demand.activePeer()).toBeNull();
    demand.requestPeer({ environmentId: a, nodeId: null });
    demand.setSurface({ routeEnvironmentId: b });
    expect(demand.activePeer()).toEqual({ environmentId: b, nodeId: null });
    demand.setSurface({ routeEnvironmentId: null });
    expect(demand.activePeer()).toEqual({ environmentId: a, nodeId: null });
    demand.setSurface({ tab: "bots" });
    expect(timers.pendingCount()).toBe(1);
    demand.requestPeer(null);
    expect(timers.pendingCount()).toBe(0);
    expect(demand.activePeer()).toBeNull();
  });

  it("an explicit pick with no peer surface open is released after the idle window", () => {
    const timers = manualTimers();
    const demand = createMobileOneHopDemand({ ...timers });
    demand.requestPeer({ environmentId: d, nodeId: null });
    expect(demand.activePeer()).toEqual({ environmentId: d, nodeId: null });
    expect(timers.pendingCount()).toBe(1);
    timers.fireAll();
    expect(demand.activePeer()).toBeNull();
    // The pick that opens a machine screen is kept by that screen, then idles out after it.
    demand.requestPeer({ environmentId: d, nodeId: null });
    demand.setSurface({ routeEnvironmentId: d });
    expect(timers.pendingCount()).toBe(0);
    demand.setSurface({ routeEnvironmentId: null });
    expect(timers.pendingCount()).toBe(1);
    timers.fireAll();
    expect(demand.activePeer()).toBeNull();
  });

  it("hybrid cap build: only focus picks choose the peer, with no idle release", () => {
    const timers = manualTimers();
    const demand = createMobileOneHopDemand({
      ...timers,
      explicitPeersOnly: true,
      readFocusedMachine: () => c,
    });
    demand.setSurface({ tab: "threads" });
    demand.setSurface({ routeEnvironmentId: b });
    expect(demand.activePeer()).toBeNull();
    demand.requestPeer({ environmentId: a, nodeId: null });
    demand.setSurface({ routeEnvironmentId: null, tab: "bots" });
    expect(demand.activePeer()).toEqual({ environmentId: a, nodeId: null });
    expect(timers.pendingCount()).toBe(0);
    // The governor's close is final until the next pick or the next foreground.
    demand.releasePeer({ environmentId: a, nodeId: null });
    expect(demand.activePeer()).toBeNull();
    demand.resumeForeground();
    expect(demand.activePeer()).toEqual({ environmentId: a, nodeId: null });
    demand.requestPeer(null);
    expect(demand.activePeer()).toBeNull();
  });

  it("a peer the governor closed in the background is wanted again in the foreground", () => {
    const demand = createMobileOneHopDemand({ ...manualTimers() });
    demand.requestPeer({ environmentId: b, nodeId: null });
    demand.setSurface({ routeEnvironmentId: b });
    demand.releasePeer({ environmentId: b, nodeId: "node-b" });
    expect(demand.activePeer()).toBeNull();
    demand.resumeForeground();
    expect(demand.activePeer()).toEqual({ environmentId: b, nodeId: null });
    // Nothing was released: a foreground return changes nothing.
    let changes = 0;
    demand.subscribe(() => {
      changes += 1;
    });
    demand.resumeForeground();
    expect(changes).toBe(0);
  });

  it("a governor-evicted peer is not redialed until it is asked for again", () => {
    const demand = createMobileOneHopDemand({ ...manualTimers() });
    demand.setSurface({ tab: "threads" });
    demand.requestPeer({ environmentId: b, nodeId: null });
    demand.releasePeer({ environmentId: null, nodeId: "other-node" });
    expect(demand.activePeer()).toEqual({ environmentId: b, nodeId: null });
    demand.releasePeer({ environmentId: b, nodeId: "node-b" });
    expect(demand.activePeer()).toBeNull();
    demand.setSurface({ tab: "bots" });
    demand.setSurface({ tab: "threads" });
    expect(demand.activePeer()).toBeNull();
    demand.requestPeer({ environmentId: b, nodeId: null });
    expect(demand.activePeer()).toEqual({ environmentId: b, nodeId: null });
  });
});
