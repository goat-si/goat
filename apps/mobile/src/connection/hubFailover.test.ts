import { EnvironmentId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  HUB_FAILBACK_PROBE_BASE_MS,
  HUB_FAILBACK_STABLE_MS,
  HUB_FAILOVER_GRACE_MS,
  createHubFailover,
  hubHealthFromConnection,
  orderHubCandidates,
  type HubCandidate,
} from "./hubFailover";

const id = (name: string) => EnvironmentId.make(name);
const PRO = id("macbook-pro");
const STUDIO = id("mac-studio");
const MINI = id("mac-mini");
const LIDGE = id("lidge");
const desktop = (environmentId: EnvironmentId): HubCandidate => ({ environmentId, desktopClass: true });
const FLEET = [PRO, STUDIO, MINI].map(desktop);

/** Starts on the preferred hub, healthy at t=0, and returns a clock the test moves by hand. */
function connectedFleet(candidates: ReadonlyArray<HubCandidate> = FLEET) {
  const failover = createHubFailover();
  let now = 0;
  failover.setCandidates(PRO, candidates, now);
  failover.reportHealth(PRO, "healthy", now);
  return {
    failover,
    at: (ms: number) => {
      now = ms;
      failover.tick(now);
      return failover.state();
    },
    report: (environmentId: EnvironmentId, health: "healthy" | "down" | "paused", ms: number) => {
      now = ms;
      failover.reportHealth(environmentId, health, now);
      return failover.state();
    },
  };
}

describe("hub failover", () => {
  it("stays on a healthy preferred hub", () => {
    const fleet = connectedFleet();
    const state = fleet.at(10 * 60_000);
    expect(state).toMatchObject({
      preferredHubId: PRO,
      activeHubId: PRO,
      failedOver: false,
      failoverReason: null,
      failbackProbeId: null,
    });
    expect(state.standbyCandidates).toEqual([STUDIO, MINI]);
  });

  it("does not move while the preferred hub is down for less than the grace period", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 1_000);
    expect(fleet.at(1_000 + HUB_FAILOVER_GRACE_MS - 1).activeHubId).toBe(PRO);
    // Back before the grace ran out: the clock restarts at the next drop.
    fleet.report(PRO, "healthy", 1_000 + HUB_FAILOVER_GRACE_MS - 1);
    fleet.report(PRO, "down", 20_000);
    expect(fleet.at(20_000 + HUB_FAILOVER_GRACE_MS - 1).failedOver).toBe(false);
  });

  it("promotes the first standby once the preferred hub stays down for the grace period", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 1_000);
    const state = fleet.at(1_000 + HUB_FAILOVER_GRACE_MS);
    expect(state).toMatchObject({
      activeHubId: STUDIO,
      failedOver: true,
      failoverReason: "preferred-unreachable",
    });
  });

  it("cascades to the next standby when the promoted one also stays down", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 0);
    fleet.at(HUB_FAILOVER_GRACE_MS);
    // The standby is dialed but never answers.
    fleet.report(STUDIO, "down", HUB_FAILOVER_GRACE_MS);
    expect(fleet.at(2 * HUB_FAILOVER_GRACE_MS - 1).activeHubId).toBe(STUDIO);
    const state = fleet.at(2 * HUB_FAILOVER_GRACE_MS);
    expect(state).toMatchObject({
      activeHubId: MINI,
      failedOver: true,
      failoverReason: "standby-unreachable",
    });
  });

  it("counts a promoted standby that never starts dialing as down", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 0);
    fleet.at(HUB_FAILOVER_GRACE_MS);
    // No report at all for Mac Studio: it still has to prove itself within the grace period.
    expect(fleet.at(2 * HUB_FAILOVER_GRACE_MS).activeHubId).toBe(MINI);
  });

  it("stays sticky on a working standby when the preferred hub returns only briefly", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 0);
    fleet.at(HUB_FAILOVER_GRACE_MS);
    fleet.report(STUDIO, "healthy", 11_000);
    fleet.report(PRO, "healthy", 20_000);
    expect(fleet.at(20_000 + HUB_FAILBACK_STABLE_MS - 1)).toMatchObject({
      activeHubId: STUDIO,
      failedOver: true,
    });
    fleet.report(PRO, "down", 20_000 + HUB_FAILBACK_STABLE_MS - 1);
    expect(fleet.at(60_000).activeHubId).toBe(STUDIO);
  });

  it("fails back once the preferred hub stays healthy for the cool-down", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 0);
    fleet.at(HUB_FAILOVER_GRACE_MS);
    fleet.report(STUDIO, "healthy", 11_000);
    fleet.report(PRO, "healthy", 20_000);
    expect(fleet.at(20_000 + HUB_FAILBACK_STABLE_MS)).toMatchObject({
      activeHubId: PRO,
      failedOver: false,
      failoverReason: null,
      failbackProbeId: null,
    });
  });

  it("keeps at most one standby dialed while it walks the whole fleet", () => {
    const fleet = connectedFleet([...FLEET, desktop(LIDGE)]);
    fleet.report(PRO, "down", 0);
    const dialed = new Set<EnvironmentId>();
    for (let ms = 0; ms <= 120_000; ms += 500) {
      const state = fleet.at(ms);
      const wanted = [state.activeHubId, state.failbackProbeId].filter((value) => value !== null);
      // One hub socket plus, at most, one failback probe of the preferred hub: never more.
      expect(new Set(wanted).size).toBeLessThanOrEqual(2);
      if (state.failbackProbeId !== null) expect(state.failbackProbeId).toBe(PRO);
      if (state.activeHubId !== null && state.activeHubId !== PRO) dialed.add(state.activeHubId);
    }
    expect([...dialed]).toEqual([STUDIO, MINI, LIDGE]);
  });

  it("waits with growing backoff once every machine failed, instead of cycling dials", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 0);
    const switches: Array<number> = [];
    let active = fleet.at(0).activeHubId;
    for (let ms = 0; ms <= 600_000; ms += 250) {
      const next = fleet.at(ms).activeHubId;
      if (next !== active) switches.push(ms);
      active = next;
    }
    // One quick round over the fleet, then each machine waits longer before it is dialed again.
    expect(switches.slice(0, 3)).toEqual([10_000, 20_000, 30_000]);
    expect(switches.length).toBeLessThan(15);
    expect(switches.filter((ms) => ms > 300_000).length).toBeLessThanOrEqual(4);
    const gaps = switches.slice(1).map((ms, index) => ms - switches[index]!);
    expect(gaps.every((gap) => gap >= HUB_FAILOVER_GRACE_MS)).toBe(true);
  });

  it("never fails over while the phone itself is offline", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "paused", 0);
    expect(fleet.at(10 * 60_000).activeHubId).toBe(PRO);
    // Online again: the grace starts over from the first real failure.
    fleet.report(PRO, "down", 10 * 60_000);
    expect(fleet.at(10 * 60_000 + HUB_FAILOVER_GRACE_MS - 1).activeHubId).toBe(PRO);
    expect(fleet.at(10 * 60_000 + HUB_FAILOVER_GRACE_MS).activeHubId).toBe(STUDIO);
  });

  it("probes the preferred hub one at a time with backoff while a standby serves", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 0);
    fleet.at(HUB_FAILOVER_GRACE_MS);
    fleet.report(STUDIO, "healthy", HUB_FAILOVER_GRACE_MS);
    // No report for the preferred hub after the drop: it is unknown, so it is probed later.
    const healthyAt = HUB_FAILOVER_GRACE_MS;
    expect(fleet.at(healthyAt + HUB_FAILBACK_PROBE_BASE_MS - 1).failbackProbeId).toBeNull();
    expect(fleet.at(healthyAt + HUB_FAILBACK_PROBE_BASE_MS).failbackProbeId).toBe(PRO);
    // The probe never connects: it ends after the grace and the next one waits longer.
    const firstEnd = healthyAt + HUB_FAILBACK_PROBE_BASE_MS + HUB_FAILOVER_GRACE_MS;
    expect(fleet.at(firstEnd).failbackProbeId).toBeNull();
    expect(fleet.at(firstEnd + HUB_FAILBACK_PROBE_BASE_MS).failbackProbeId).toBeNull();
    expect(fleet.at(firstEnd + 2 * HUB_FAILBACK_PROBE_BASE_MS).failbackProbeId).toBe(PRO);
    // This probe connects and stays healthy: clean failback after the cool-down.
    const probeAt = firstEnd + 2 * HUB_FAILBACK_PROBE_BASE_MS;
    fleet.report(PRO, "healthy", probeAt + 1_000);
    expect(fleet.at(probeAt + 1_000 + HUB_FAILBACK_STABLE_MS)).toMatchObject({
      activeHubId: PRO,
      failedOver: false,
      failbackProbeId: null,
    });
  });

  it("holds the failback probe while the peer slot is taken, without counting misses", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 0);
    fleet.at(HUB_FAILOVER_GRACE_MS);
    fleet.report(STUDIO, "healthy", HUB_FAILOVER_GRACE_MS);
    // The person keeps another machine open on the peer slot for half an hour.
    fleet.failover.setProbeAllowed(false, HUB_FAILOVER_GRACE_MS);
    for (let ms = HUB_FAILOVER_GRACE_MS; ms <= 30 * 60_000; ms += 1_000) {
      expect(fleet.at(ms).failbackProbeId).toBeNull();
    }
    expect(fleet.failover.nextDeadlineMs(30 * 60_000)).toBeNull();
    // The slot frees: the overdue probe runs at once, not after a grown backoff.
    fleet.failover.setProbeAllowed(true, 30 * 60_000);
    expect(fleet.failover.state().failbackProbeId).toBe(PRO);
    // A probe cut short by a new peer is not a miss either: the next one comes after the base wait.
    fleet.failover.setProbeAllowed(false, 30 * 60_000 + 1_000);
    expect(fleet.failover.state().failbackProbeId).toBeNull();
    fleet.failover.setProbeAllowed(true, 30 * 60_000 + 2_000);
    expect(fleet.failover.state().failbackProbeId).toBe(PRO);
  });

  it("reports the next time it needs a tick, and nothing while settled", () => {
    const fleet = connectedFleet();
    expect(fleet.failover.nextDeadlineMs(0)).toBeNull();
    fleet.report(PRO, "down", 5_000);
    expect(fleet.failover.nextDeadlineMs(5_000)).toBe(5_000 + HUB_FAILOVER_GRACE_MS);
  });

  it("restarts from a new preferred hub and drops a vanished active hub", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 0);
    fleet.at(HUB_FAILOVER_GRACE_MS);
    expect(fleet.failover.state().activeHubId).toBe(STUDIO);
    fleet.failover.setCandidates(MINI, FLEET, 11_000);
    expect(fleet.failover.state()).toMatchObject({ preferredHubId: MINI, activeHubId: MINI });
    fleet.failover.setCandidates(MINI, [desktop(PRO), desktop(STUDIO)], 12_000);
    expect(fleet.failover.state()).toMatchObject({ preferredHubId: null, activeHubId: PRO });
    fleet.failover.setCandidates(null, [], 13_000);
    expect(fleet.failover.state().activeHubId).toBeNull();
  });

  it("preserves healthySince when preferredHubId changes to an already-healthy hub (no 10s false failover)", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 0);
    fleet.at(HUB_FAILOVER_GRACE_MS);
    expect(fleet.failover.state().activeHubId).toBe(STUDIO);
    fleet.report(STUDIO, "healthy", 11_000);

    // Promoting an already-connected standby to preferred must not mark it down or fail over 10s later.
    fleet.failover.setCandidates(STUDIO, FLEET, 12_000);
    expect(fleet.failover.state()).toMatchObject({
      preferredHubId: STUDIO,
      activeHubId: STUDIO,
      failedOver: false,
    });
    expect(fleet.failover.nextDeadlineMs(12_000)).toBeNull();
    expect(fleet.at(12_000 + HUB_FAILOVER_GRACE_MS + 1_000)).toMatchObject({
      preferredHubId: STUDIO,
      activeHubId: STUDIO,
      failedOver: false,
    });
  });

  it("prunes stale backoff and health history for removed candidates so re-pairing starts fresh", () => {
    const fleet = connectedFleet();
    fleet.report(PRO, "down", 0);
    // Walk through enough failures so PRO accumulates a long retry backoff (> 60s).
    for (let ms = HUB_FAILOVER_GRACE_MS; ms <= 180_000; ms += HUB_FAILOVER_GRACE_MS) {
      fleet.at(ms);
    }
    fleet.report(STUDIO, "healthy", 180_000);
    fleet.report(MINI, "healthy", 181_000);
    // Unpair PRO and MINI, then re-pair them shortly after.
    fleet.failover.setCandidates(STUDIO, [desktop(STUDIO)], 182_000);
    fleet.failover.setCandidates(STUDIO, [desktop(STUDIO), desktop(PRO), desktop(MINI)], 183_000);
    // MINI lost its stale lastHealthyAt on removal, so catalog order puts PRO before MINI.
    expect(fleet.failover.state().standbyCandidates).toEqual([PRO, MINI]);
    // If STUDIO now goes down, re-paired PRO must not inherit stale failedUntil backoff.
    fleet.report(STUDIO, "down", 184_000);
    expect(fleet.at(184_000 + HUB_FAILOVER_GRACE_MS)).toMatchObject({
      activeHubId: PRO,
      failedOver: true,
    });
  });
});

describe("hub candidate order", () => {
  it("puts the preferred hub first, then desktop machines by last healthy time, then catalog order", () => {
    const proxied: HubCandidate = { environmentId: LIDGE, desktopClass: false };
    expect(
      orderHubCandidates({
        preferredHubId: MINI,
        candidates: [proxied, desktop(PRO), desktop(STUDIO), desktop(MINI)],
        lastHealthyAtMs: new Map([
          [PRO, 100],
          [STUDIO, 500],
          [LIDGE, 900],
        ]),
      }),
    ).toEqual([MINI, STUDIO, PRO, LIDGE]);
    expect(
      orderHubCandidates({
        preferredHubId: id("gone"),
        candidates: [desktop(PRO), desktop(STUDIO)],
        lastHealthyAtMs: new Map(),
      }),
    ).toEqual([PRO, STUDIO]);
  });

  it("never stands by on a machine reached only through a hub, unless it is the preferred hub", () => {
    const viaHub: HubCandidate = { environmentId: LIDGE, desktopClass: false, standby: false };
    expect(
      orderHubCandidates({
        preferredHubId: PRO,
        candidates: [desktop(PRO), viaHub, desktop(STUDIO)],
        lastHealthyAtMs: new Map(),
      }),
    ).toEqual([PRO, STUDIO]);
    expect(
      orderHubCandidates({
        preferredHubId: LIDGE,
        candidates: [desktop(PRO), viaHub],
        lastHealthyAtMs: new Map(),
      }),
    ).toEqual([LIDGE, PRO]);
  });
});

describe("hub health", () => {
  it("reads health from a supervisor state and pauses while the phone is offline or idle", () => {
    const online = { desired: true, network: "online" as const };
    expect(hubHealthFromConnection({ ...online, phase: "connected" })).toBe("healthy");
    expect(hubHealthFromConnection({ ...online, phase: "connecting" })).toBe("down");
    expect(hubHealthFromConnection({ ...online, phase: "backoff" })).toBe("down");
    expect(hubHealthFromConnection({ ...online, phase: "blocked" })).toBe("down");
    expect(hubHealthFromConnection({ ...online, network: "offline", phase: "backoff" })).toBe(
      "paused",
    );
    // Not dialed (yet): no news either way.
    expect(hubHealthFromConnection({ ...online, desired: false, phase: "available" })).toBe("idle");
  });
});

