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
});
