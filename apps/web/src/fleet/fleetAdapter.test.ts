import { describe, expect, it } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import { createGoat2FleetAdapter } from "./fleetAdapter";
import { machineMatchesStatusFilter, reconcileHostControls } from "./fleetHelpers";

const since = "2026-11-29T00:00:00.000Z";
const sample = (cpuPercent: number): HostSample => ({
  cpuPercent, memoryUsedBytes: 8, memoryTotalBytes: 16, loadPerCore: 0.2,
  disk: { level: "ok", since, availableBytes: 50, totalBytes: 100 }, maxThreads: null, heavySlots: 0,
  pressure: { level: "ok", since, reasons: [], loadPerCore: 0.2, eventLoopDelayMs: null },
  admission: { running: 3, waiting: 0, waitingThreadIds: [], maxRuns: null },
});
const snapshot = (cpu: number): FleetSnapshot => ({
  machines: [{ status: { machine: { nodeId: "dev-1", name: "Box" }, state: "online", version: "1" }, sample: sample(cpu) }],
});

describe("GOAT 2 fleet adapter (lane R-E)", () => {
  it("returns the same view for the same snapshot, so the memoized graph does not redraw", () => {
    const adapt = createGoat2FleetAdapter(() => 1000);
    const input = snapshot(10);
    const first = adapt(input, true);
    expect(adapt(input, true)).toBe(first);
    expect(adapt(input, false)).not.toBe(first);
    expect(first.snapshot.machines[0]).toMatchObject({ id: "dev-1", label: "Box", running: 3, answering: true });
    expect(first.snapshot.totals).toEqual({ running: 3, attention: 0, reported: 0, machines: 1 });
    expect(first.connections.get("dev-1")?.state).toBe("connected");
    expect(first.currentMachineId).toBe("dev-1");
    // No need-you counts from the host yet (lane C's FleetMachine.work, R-C3).
    expect(first.attentionKnown).toBe(false);
    const counted = snapshot(10);
    (counted.machines[0] as unknown as { work: unknown }).work = { running: 3, attention: 2, agents: [] };
    const known = adapt(counted, true);
    expect(known.attentionKnown).toBe(true);
    expect(known.snapshot.totals.attention).toBe(2);
  });
  it("keeps the last snapshot as last known while disconnected", () => {
    const adapt = createGoat2FleetAdapter(() => 1000);
    const view = adapt(snapshot(10), false);
    expect(view.connections.get("dev-1")?.state).toBe("reconnecting");
    expect(view.heat.get("dev-1")?.status).toBe("stale");
  });
  it("reads a refused feed as last known on an open connection", () => {
    const adapt = createGoat2FleetAdapter(() => 1000);
    const view = adapt(snapshot(10), true, true);
    expect(view.refused).toBe(true);
    expect(view.connections.get("dev-1")?.label).toBe("Last known");
    expect(view.heat.get("dev-1")?.status).toBe("stale");
  });
  it("carries v1's heat hysteresis across snapshots", () => {
    const adapt = createGoat2FleetAdapter(() => 1000);
    const hot = adapt(snapshot(99), true).heat.get("dev-1")!;
    expect(hot.tier).not.toBe("normal");
    // A reading just under the threshold that raised it keeps the tier (v1 fleetHeatTier margins).
    const after = adapt(snapshot(97), true).heat.get("dev-1")!;
    expect(after.tier).toBe(hot.tier);
    expect(adapt(snapshot(5), true).heat.get("dev-1")!.tier).toBe("normal");
  });
  it("records history once per new reading, not for a snapshot that only changed run counts", () => {
    let now = 1000;
    const adapt = createGoat2FleetAdapter(() => now);
    const first = adapt(snapshot(10), true);
    const key = [...first.history.keys()][0]!;
    expect(first.history.get(key)).toHaveLength(1);
    // Same reading, new snapshot object (a run started): no new point.
    now = 2000;
    const counts = snapshot(10);
    counts.machines[0]!.sample!.admission.running = 4;
    const same = adapt(counts, true);
    expect(same.history.get(key)).toHaveLength(1);
    expect(same.snapshot.machines[0]!.running).toBe(4);
    // A new reading adds a point, and the history carries over from view to view.
    now = 3000;
    expect(adapt(snapshot(40), true).history.get(key)).toHaveLength(2);
  });
});

describe("GOAT 2 fleet adapter: known and unknown counts (lane R-E slice F)", () => {
  const since = "2026-11-29T00:00:00.000Z";
  const sample = { cpuPercent: 1, memoryUsedBytes: 1, memoryTotalBytes: 2, loadPerCore: 0.1,
    disk: { level: "ok", since, availableBytes: 1, totalBytes: 2 }, maxThreads: null, heavySlots: 0,
    pressure: { level: "ok", since, reasons: [], loadPerCore: 0.1, eventLoopDelayMs: null },
    admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null } } as const;
  const machine = (id: string, extra: Record<string, unknown> = {}) =>
    ({ status: { machine: { nodeId: id, name: id }, state: "online" }, ...extra }) as unknown as import("@goat2/contracts-rs").FleetMachine;
  it("a machine with neither counters nor a sample has an unknown running count", () => {
    const view = createGoat2FleetAdapter(() => 1)({ machines: [machine("a")] }, true);
    expect(view.runningKnown).toBe(false);
    expect(view.runningKnownIds.has("a")).toBe(false);
    expect(view.attentionKnown).toBe(false);
  });
  it("known zero counts are known", () => {
    const view = createGoat2FleetAdapter(() => 1)({ machines: [machine("a", { work: { running: 0, attention: 0, agents: [] } })] }, true);
    expect(view.runningKnown).toBe(true);
    expect(view.attentionKnown).toBe(true);
    expect(view.snapshot.totals).toMatchObject({ running: 0, attention: 0 });
  });
  it("totals are known only when every counted machine reports them", () => {
    const view = createGoat2FleetAdapter(() => 1)({ machines: [
      machine("a", { work: { running: 1, attention: 1, agents: [] } }),
      machine("b", { sample }),
    ] }, true);
    // b reports running through its sample but no need-you counts: the need-you total would be partial.
    expect(view.runningKnown).toBe(true);
    expect(view.attentionKnown).toBe(false);
    // Counts from a machine that is not counted (offline) do not make the totals known.
    const offline = createGoat2FleetAdapter(() => 1)({ machines: [
      machine("a"),
      { ...machine("c", { work: { running: 0, attention: 0, agents: [] } }), status: { machine: { nodeId: "c", name: "c" }, state: "offline" } } as never,
    ] }, true);
    expect(offline.attentionKnown).toBe(false);
    expect(offline.runningKnown).toBe(false);
  });
});

describe("Fleet screen text with unknown counts (lane R-E slice F review)", () => {
  const machine = (id: string, state: string, extra: Record<string, unknown> = {}) =>
    ({ status: { machine: { nodeId: id, name: id }, state }, ...extra }) as unknown as import("@goat2/contracts-rs").FleetMachine;
  it("a machine without counters or a sample reads 'Syncing…', not 0 running", async () => {
    const { machineLine } = await import("./FleetScreen");
    const view = createGoat2FleetAdapter(() => 1)({ machines: [machine("a", "online")] }, true);
    expect(machineLine(view, view.snapshot.machines[0]!, true)).toBe("Syncing…");
    const known = createGoat2FleetAdapter(() => 1)({ machines: [machine("a", "online", { work: { running: 0, attention: 0, agents: [] } })] }, true);
    expect(machineLine(known, known.snapshot.machines[0]!, true)).toBe("0 running");
  });
  it("the Overview badge shows a need-you total only when it is complete", async () => {
    const { overviewAttention } = await import("./FleetScreen");
    const mixed = createGoat2FleetAdapter(() => 1)({ machines: [
      machine("a", "online", { work: { running: 1, attention: 2, agents: [] } }),
      machine("b", "online"),
    ] }, true);
    expect(overviewAttention(mixed)).toBeNull();
    const complete = createGoat2FleetAdapter(() => 1)({ machines: [machine("a", "online", { work: { running: 1, attention: 2, agents: [] } })] }, true);
    expect(overviewAttention(complete)).toBe(2);
    // An offline machine is outside the totals, as in v1 (only answering GOAT servers are counted; its shells are
    // too stale to count, packages/client-runtime/src/state/fleet.ts:445-447, 609-612 @916b5ccc1b2).
    const withOffline = createGoat2FleetAdapter(() => 1)({ machines: [
      machine("a", "online", { work: { running: 1, attention: 2, agents: [] } }),
      machine("b", "offline"),
    ] }, true);
    expect(overviewAttention(withOffline)).toBe(2);
    expect(withOffline.snapshot.totals.machines).toBe(1);
  });
});

describe("GOAT 2 fleet adapter: host-reported Home and relay metadata (zero fabrication)", () => {
  const machine = (id: string, name: string, extra: Record<string, unknown> = {}) =>
    ({
      status: { machine: { nodeId: id, name }, state: "online", version: "1" },
      ...extra,
    }) as unknown as import("@goat2/contracts-rs").FleetMachine;

  it("returns null Home and null relay bytes when host has not reported metadata (never fabricates)", () => {
    const view = createGoat2FleetAdapter(() => 1)({
      machines: [machine("dev-1", "Studio"), machine("dev-2", "Worker")],
    }, true);
    expect(view.homeMachineId).toBeNull();
    expect(view.homeMachineName).toBeNull();
    expect(view.relayBytesByMachine.size).toBe(0);
    expect(view.relayBytesByMachine.has("dev-1")).toBe(false);
    expect(view.relayTotalBytesToday).toBeNull();
  });

  it("reads host-reported home and relay metadata via shared fleetControlMeta parser", () => {
    const snapshot = {
      home: { nodeId: "dev-2", name: "Home Server", voterCount: 3, healthy: true },
      machines: [
        machine("dev-1", "Studio", { relayBytesToday: 1024 * 512 }),
        machine("dev-2", "Home Server", { relayBytesToday: 1024 * 1024 * 3 }),
      ],
    } as unknown as FleetSnapshot;
    const view = createGoat2FleetAdapter(() => 1)(snapshot, true);
    expect(view.homeMachineId).toBe("dev-2");
    expect(view.homeMachineName).toBe("Home Server");
    expect(view.relayBytesByMachine.get("dev-1")).toBe(524_288);
    expect(view.relayBytesByMachine.get("dev-2")).toBe(3_145_728);
    expect(view.relayTotalBytesToday).toBe(3_670_016);

    const explicitTotal = {
      home: { nodeId: "dev-1", voterCount: 2, healthy: true },
      relay: {
        bytesToday: 9_000_000,
        capBytes: 10_000_000,
        perMachineBytes: { "dev-1": 1_000_000 },
      },
      machines: [
        machine("dev-1", "Studio"),
        machine("dev-2", "Home Server"),
      ],
    } as unknown as FleetSnapshot;
    const explicitView = createGoat2FleetAdapter(() => 2)(explicitTotal, true);
    expect(explicitView.homeMachineId).toBe("dev-1");
    expect(explicitView.homeMachineName).toBe("Studio");
    expect(explicitView.relayTotalBytesToday).toBe(9_000_000);
    expect(explicitView.relayBytesByMachine.get("dev-1")).toBe(1_000_000);
    expect(explicitView.relayBytesByMachine.has("dev-2")).toBe(false);
  });

  it("handles an empty machine list with null Home and null relay total", () => {
    const view = createGoat2FleetAdapter(() => 1)({ machines: [] }, true);
    expect(view.homeMachineId).toBeNull();
    expect(view.homeMachineName).toBeNull();
    expect(view.relayTotalBytesToday).toBeNull();
    expect(view.relayBytesByMachine.size).toBe(0);
    expect(view.drainStates.size).toBe(0);
    expect(view.controlPlane).toBeNull();
  });

  it("reads host-reported drainState across machine, status, and snapshot map without fabricating missing states", () => {
    const withDrainStates = {
      drainStates: { "dev-3": "drained", "dev-4": "invalid_value" },
      machines: [
        machine("dev-1", "Studio", { drainState: "cordoned" }),
        {
          status: { machine: { nodeId: "dev-2", name: "Worker" }, state: "online", version: "1", drainState: "draining" },
        },
        machine("dev-3", "Drained Node"),
        machine("dev-4", "Plain Node"),
      ],
    } as unknown as FleetSnapshot;

    const view = createGoat2FleetAdapter(() => 1)(withDrainStates, true);
    expect(view.drainStates.get("dev-1")).toBe("cordoned");
    expect(view.drainStates.get("dev-2")).toBe("draining");
    expect(view.drainStates.get("dev-3")).toBe("drained");
    expect(view.drainStates.has("dev-4")).toBe(false);
  });

  it("parses Raft controlPlane health and home.healthy fallback without fabricating degradation", () => {
    const quorumLost = {
      controlPlane: {
        state: "quorum_lost",
        hasQuorum: false,
        leaderNodeId: "dev-1",
        voters: ["dev-1", "dev-2", "dev-3"],
        raftServiceHealthy: false,
        error: "2 of 3 voters unreachable",
      },
      machines: [machine("dev-1", "Studio Home")],
    } as unknown as FleetSnapshot;
    const lostView = createGoat2FleetAdapter(() => 1)(quorumLost, true);
    expect(lostView.controlPlane).toMatchObject({
      state: "quorum_lost",
      hasQuorum: false,
      leaderNodeId: "dev-1",
      leaderName: "Studio Home",
      voterCount: 3,
      raftServiceHealthy: false,
      superseded: false,
      error: "2 of 3 voters unreachable",
    });

    const homeUnhealthy = {
      home: { nodeId: "dev-1", name: "Studio Home", voterCount: 3, healthy: false },
      machines: [machine("dev-1", "Studio Home")],
    } as unknown as FleetSnapshot;
    const degradedView = createGoat2FleetAdapter(() => 2)(homeUnhealthy, true);
    expect(degradedView.controlPlane).toMatchObject({
      state: "degraded",
      hasQuorum: false,
      leaderNodeId: "dev-1",
      leaderName: "Studio Home",
      voterCount: 3,
    });

    const homeHealthy = {
      home: { nodeId: "dev-1", name: "Studio Home", voterCount: 3, healthy: true },
      machines: [machine("dev-1", "Studio Home")],
    } as unknown as FleetSnapshot;
    const healthyView = createGoat2FleetAdapter(() => 3)(homeHealthy, true);
    expect(healthyView.controlPlane?.state).toBe("healthy");
    expect(healthyView.controlPlane?.hasQuorum).toBe(true);
  });

  it("keeps optimistic overrides across stale pre-mutation snapshots and reconciles on authoritative transitions", () => {
    const snap1 = { machines: [] };
    const snap2Stale = { machines: [] };
    const snap3Confirmed = { machines: [] };
    const snap4Transitioned = { machines: [] };

    const overrides = {
      "dev-1": { mode: "active" as const, baseline: "cordoned" as const, snapshotRef: snap1 },
    };

    // Stale telemetry tick still reporting old baseline "cordoned": override stays "active" (no flicker).
    expect(reconcileHostControls(new Map([["dev-1", "cordoned"]]), overrides, snap2Stale)).toEqual({
      "dev-1": "active",
    });

    // Host confirms "active" (or omits "dev-1"): reconciles cleanly.
    expect(reconcileHostControls(new Map(), overrides, snap3Confirmed)).toEqual({});

    // Host transitions to a new authoritative state ("draining"): snapshot wins immediately.
    expect(reconcileHostControls(new Map([["dev-1", "draining"]]), overrides, snap4Transitioned)).toEqual({
      "dev-1": "draining",
    });
  });
});

it("blocks the refused identity, not the holder of its claimed device", () => {
  const input: FleetSnapshot = {
    ...snapshot(10),
    alerts: [{ kind: "identity", tone: "destructive", key: "suspect:identity", label: "Unknown", detail: "Refused", machine: { nodeId: "suspect", name: "Unknown" }, holder: { nodeId: "dev-1", name: "Box" } }],
  };
  const blocked = createGoat2FleetAdapter(() => 1)(input, true).identityBlockedIds;
  expect(blocked.has("suspect")).toBe(true);
  expect(blocked.has("dev-1")).toBe(false);
});

describe("Fleet: a machine switched Off (#4778)", () => {
  const machine = (id: string, extra: Record<string, unknown> = {}, status: Record<string, unknown> = {}) =>
    ({ status: { machine: { nodeId: id, name: id }, state: "online", ...status }, ...extra }) as unknown as import("@goat2/contracts-rs").FleetMachine;
  const on = () => machine("on", { work: { running: 2, attention: 1, agents: [] } }, { enabled: true });
  // Pen still sees the machine, so an Off machine arrives as state "online" with no sample or work (fleet_rows.rs).
  const off = (extra: Record<string, unknown> = {}) => machine("off", extra, { enabled: false });

  it("is not answering, so it stays out of the totals and does not hold runningKnown back", () => {
    const view = createGoat2FleetAdapter(() => 1)({ machines: [on(), off()] }, true);
    expect(view.snapshot.machines.find((m) => m.id === "off")?.answering).toBe(false);
    expect(view.snapshot.totals).toMatchObject({ running: 2, attention: 1, machines: 1 });
    expect(view.runningKnown).toBe(true);
    expect(view.attentionKnown).toBe(true);
    expect(view.connections.get("off")?.label).toBe("Switched off");
    expect(view.connections.get("on")?.state).toBe("connected");
  });

  it("a stale cached reading from before it was switched off counts for nothing", () => {
    const hot = { ...sample(99), admission: { running: 4, waiting: 0, waitingThreadIds: [], maxRuns: null } };
    const stale = { cached: true, sample: hot, work: { running: 5, attention: 3, agents: [{ instanceId: "codex", running: 5, attention: 3 }] } };
    const view = createGoat2FleetAdapter(() => 1)({ machines: [on(), off(stale)] }, true);
    expect(view.snapshot.totals).toMatchObject({ running: 2, attention: 1, machines: 1 });
    expect(view.snapshot.machines.find((m) => m.id === "off")).toMatchObject({ running: 0, attention: 0, agents: [] });
    // No reading for the table bars, Analysis or heat, and no known run count.
    expect(view.samples.has("off")).toBe(false);
    expect(view.entries.has("off")).toBe(false);
    expect(view.heat.get("off")?.status).toBe("none");
    expect(view.runningKnownIds.has("off")).toBe(false);
    expect(machineMatchesStatusFilter(view, "off", true, "attention")).toBe(false);
  });

  it("a closed or refused feed still reads as reconnecting or last known first", () => {
    const adapt = createGoat2FleetAdapter(() => 1);
    expect(adapt({ machines: [off()] }, false).connections.get("off")?.label).toBe("Reconnecting");
    expect(adapt({ machines: [off()] }, true, true).connections.get("off")?.label).toBe("Last known");
  });

  it("reads 'Switched off' with a grey dot, counts as off and filters as Offline", async () => {
    const { machineLine, summaryLine, dotOf } = await import("./FleetScreen");
    const view = createGoat2FleetAdapter(() => 1)({ machines: [on(), off()] }, true);
    const offMachine = view.snapshot.machines.find((m) => m.id === "off")!;
    expect(machineLine(view, offMachine, true)).toBe("Switched off");
    expect(dotOf(view, "off", true)).toBe(dotOf(view, "missing", true));
    expect(dotOf(view, "off", true)).not.toBe(dotOf(view, "on", true));
    expect(summaryLine(view, true)).toBe("1 online · 1 off · 2 running · 1 need you");
    expect(machineMatchesStatusFilter(view, "off", true, "online")).toBe(false);
    expect(machineMatchesStatusFilter(view, "off", true, "offline")).toBe(true);
  });

  it("turned back On it follows the host again: syncing, then its counts", async () => {
    const { machineLine } = await import("./FleetScreen");
    const adapt = createGoat2FleetAdapter(() => 1);
    adapt({ machines: [off()] }, true);
    const syncing = adapt({ machines: [machine("off", {}, { enabled: true })] }, true);
    expect(machineLine(syncing, syncing.snapshot.machines[0]!, true)).toBe("Syncing…");
    const live = adapt({ machines: [machine("off", { work: { running: 1, attention: 0, agents: [] } }, { enabled: true })] }, true);
    expect(machineLine(live, live.snapshot.machines[0]!, true)).toBe("1 running");
    expect(live.snapshot.machines[0]!.answering).toBe(true);
  });

  it("an older host that sends no switch keeps today's reading", async () => {
    const { machineLine } = await import("./FleetScreen");
    const view = createGoat2FleetAdapter(() => 1)({ machines: [machine("old")] }, true);
    expect(view.snapshot.machines[0]!.answering).toBe(true);
    expect(machineLine(view, view.snapshot.machines[0]!, true)).toBe("Syncing…");
  });

  it("infers provider drivers for remote numbered accounts (antigravity-3, codex-2, claude-2) missing from local catalog", () => {
    const view = createGoat2FleetAdapter(() => 1)(
      {
        machines: [
          machine("lidge", {
            work: {
              running: 3,
              attention: 0,
              agents: [
                { instanceId: "antigravity-3", running: 1, attention: 0 },
                { instanceId: "codex-2", running: 1, attention: 0 },
                { instanceId: "claude-2", running: 1, attention: 0 },
              ],
            },
          }),
        ],
      },
      true,
      false,
      [],
    );
    expect(view.snapshot.machines[0]!.agents.map((a) => [a.key, a.driver])).toEqual([
      ["antigravity-3", "antigravity"],
      ["codex-2", "codex"],
      ["claude-2", "claudeAgent"],
    ]);
  });
});
