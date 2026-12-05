import { describe, expect, it } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import { criticalKinds, kindTone, machineSample, strainedMachines } from "./hostLoad.ts";

const since = "2026-12-04T00:00:00Z";
function sample(over: { reasons?: Array<{ signal: string; level: "elevated" | "critical" }>; disk?: string; level?: string } = {}): HostSample {
  return {
    cpuPercent: 42,
    memoryUsedBytes: 6 * 1024 ** 3,
    memoryTotalBytes: 16 * 1024 ** 3,
    loadPerCore: 0.5,
    disk: { level: over.disk ?? "ok", since, availableBytes: 20 * 1024 ** 3, totalBytes: 500 * 1024 ** 3 },
    maxThreads: null,
    heavySlots: 0,
    pressure: {
      level: over.level ?? ((over.reasons ?? []).some((r) => r.level === "critical") ? "critical" : "ok"),
      since,
      reasons: (over.reasons ?? []).map((r) => ({ ...r, message: r.signal + " is high" })),
      loadPerCore: 0.5,
      eventLoopDelayMs: null,
    },
    admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
  } as unknown as HostSample;
}
function machine(nodeId: string, s: HostSample | null, extra: { path?: string | null; state?: string; cached?: boolean; lastSeenAt?: string } = {}) {
  return {
    status: { machine: { nodeId, name: nodeId === "here" ? "Studio" : "Mini " + nodeId }, state: extra.state ?? "online", path: extra.path ?? null, ...(extra.lastSeenAt ? { lastSeenAt: extra.lastSeenAt } : {}), protocolVersion: 1 },
    sample: s,
    ...(extra.cached ? { cached: true } : {}),
  };
}
const fleet = (...machines: ReturnType<typeof machine>[]) => ({ machines }) as unknown as FleetSnapshot;

describe("host load (P1-03.7 c, upstream #44713/#44714)", () => {
  it("maps pressure reasons to memory, disk and CPU, with the disk level counted for disk", () => {
    const s = sample({ reasons: [{ signal: "memory", level: "critical" }, { signal: "load", level: "elevated" }], disk: "warning" });
    expect(kindTone(s, "memory")).toBe("critical");
    expect(kindTone(s, "cpu")).toBe("elevated");
    expect(kindTone(s, "disk")).toBe("elevated");
    expect(criticalKinds(s)).toEqual(["memory"]);
    expect(criticalKinds(sample({ reasons: [{ signal: "event_loop", level: "critical" }], disk: "critical" }))).toEqual(["disk", "cpu"]);
  });

  it("warns only for critical, live machines and never while disconnected", () => {
    const strained = fleet(
      machine("here", sample({ reasons: [{ signal: "memory", level: "critical" }] })),
      machine("busy", sample({ reasons: [{ signal: "cpu", level: "elevated" }] }), { path: "direct" }),
      machine("gone", sample({ reasons: [{ signal: "cpu", level: "critical" }] }), { path: "relay", state: "offline" }),
      machine("stale", sample({ reasons: [{ signal: "cpu", level: "critical" }] }), { path: "relay", cached: true }),
      machine("full", sample({ disk: "critical" }), { path: "direct" }),
    );
    expect(strainedMachines(strained, true).map((m) => [m.nodeId, m.local, m.kinds])).toEqual([
      ["here", true, ["memory"]],
      ["full", false, ["disk"]],
    ]);
    expect(strainedMachines(strained, false)).toEqual([]);
    expect(strainedMachines(null, true)).toEqual([]);
  });

  it("warns for a machine whose workspace folders do not answer, with the host's hint, even without pressure", () => {
    const stuck = { ...sample(), foldersNotResponding: [{ path: "/Volumes/GOAT2/wt", since, likelyMacosPermission: true, hint: "Allow goat2-host in Full Disk Access." }] } as HostSample;
    const strained = strainedMachines(fleet(machine("here", sample()), machine("mini", stuck, { path: "direct" })), true);
    expect(strained.map((m) => [m.nodeId, m.kinds])).toEqual([["mini", ["folders"]]]);
    expect(strained[0]?.folders.map((f) => [f.path, f.hint])).toEqual([["/Volumes/GOAT2/wt", "Allow goat2-host in Full Disk Access."]]);
    const both = { ...stuck, disk: { ...stuck.disk, level: "critical" } } as HostSample;
    expect(strainedMachines(fleet(machine("here", both)), true)[0]?.kinds).toEqual(["disk", "folders"]);
  });

  it("finds the thread's machine: this one by its missing path, another by node id", () => {
    const here = sample();
    const there = sample({ reasons: [{ signal: "memory", level: "elevated" }] });
    const snapshot = fleet(machine("there", there, { path: "direct" }), machine("here", here));
    expect(machineSample(snapshot, true, null)).toBe(here);
    expect(machineSample(snapshot, true, "there")).toBe(there);
    expect(machineSample(snapshot, true, "unknown")).toBeNull();
    expect(machineSample(snapshot, false, null)).toBeNull();
    expect(machineSample(fleet(machine("here", here, { cached: true })), true, null)).toBeNull();
  });

  it("does not take a remote machine with an unnamed route for this one", () => {
    // An older Pen names no route, so a connected remote machine has no path either; it has a lastSeenAt.
    const here = sample();
    const there = sample({ reasons: [{ signal: "memory", level: "critical" }] });
    const snapshot = fleet(machine("a-remote", there, { lastSeenAt: "2026-12-05T00:00:00Z" }), machine("here", here));
    expect(machineSample(snapshot, true, null)).toBe(here);
    expect(strainedMachines(snapshot, true).map((m) => [m.nodeId, m.local])).toEqual([["a-remote", false]]);
  });
});
