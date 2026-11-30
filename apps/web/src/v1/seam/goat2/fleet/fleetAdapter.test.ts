import { describe, expect, it } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import { createGoat2FleetAdapter } from "./fleetAdapter";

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
  it("a machine without counters or a sample reads 'Reading…', not 0 running", async () => {
    const { machineLine } = await import("./FleetScreen");
    const view = createGoat2FleetAdapter(() => 1)({ machines: [machine("a", "online")] }, true);
    expect(machineLine(view, view.snapshot.machines[0]!, true)).toBe("Reading…");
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
