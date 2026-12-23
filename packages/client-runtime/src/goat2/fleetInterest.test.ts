import { expect, it } from "@effect/vitest";
import { FleetInterestSession, visibleFleetMachines } from "@goat2/client/fleet-interest";
import { applyFleetSummaryFrame, createFleetSummaryState } from "@goat2/client";
import type { FleetMachine, FleetMachineSummary } from "@goat2/contracts-rs";

it("keeps a remote machine visible while its fleet state flaps online/offline", () => {
  const sent: string[] = [];
  const session = new FleetInterestSession("flap-env", "local", {
    openMachine: (machine) => sent.push(`${machine.nodeId}:open`),
    setMachineInterest: (machine, level) => sent.push(`${machine.nodeId}:${level}`),
  });
  const fleet = (state: "online" | "offline") =>
    [
      { status: { machine: { nodeId: "local", name: "Local" }, state: "online" } },
      { status: { machine: { nodeId: "peer", name: "Peer" }, state } },
    ] as unknown as Parameters<FleetInterestSession["update"]>[0];
  session.update(fleet("online"));
  expect(sent).toContain("peer:visible");
  const before = sent.length;
  session.update(fleet("offline"));
  session.update(fleet("online"));
  session.update(fleet("offline"));
  // no demotion and no duplicate frames while the peer flaps
  expect(sent.slice(before)).toEqual([]);
  session.close();
});

// Fleet of 100 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md, phone row): the phone held "visible" only the
// first 8 machines by fleet order, so a machine with running or waiting threads past the 8th never had its cards relayed.
it("holds every machine with work visible in a fleet of 100, then fills idle ones up to 8", () => {
  const levels = new Map<string, string>();
  const sink = {
    openMachine: () => {},
    setMachineInterest: (machine: { nodeId: string }, level: string) => {
      levels.set(machine.nodeId, level);
    },
  };
  const fleetOf = (busy: ReadonlySet<number>) => [
    { status: { machine: { nodeId: "local", name: "Local" }, state: "online" } },
    ...Array.from({ length: 100 }, (_, n) => ({
      status: { machine: { nodeId: "m" + String(n).padStart(3, "0"), name: "Worker " + n }, state: "online" },
      work: { running: busy.has(n) ? 1 : 0, attention: 0, agents: [] },
    })),
  ] as unknown as ReadonlyArray<FleetMachine>;
  const visibleIds = () => [...levels].filter(([, level]) => level === "visible").map(([id]) => id).sort();
  const session = new FleetInterestSession("env-100", "local", sink);
  try {
    // 12 busy machines, all past the first 8: every one of them is visible, no idle filler is needed.
    const busy = new Set([20, 31, 42, 53, 64, 75, 86, 90, 95, 97, 98, 99]);
    session.update(fleetOf(busy));
    expect(visibleIds()).toEqual([...busy].map((n) => "m" + String(n).padStart(3, "0")).sort());
    expect(visibleFleetMachines(fleetOf(busy), "local")).toHaveLength(12);

    // Work moves: only m050 is busy now (a counts-only change still re-ranks), so m050 plus the first 7 idle machines.
    session.update(fleetOf(new Set([50])));
    expect(visibleIds()).toEqual(["m000", "m001", "m002", "m003", "m004", "m005", "m006", "m050"]);
    expect(levels.get("m099")).toBe("summary");
  } finally {
    session.close();
  }
});

// P0-A (subscribe_fleet_summary work drop): driven by the compact summary feed, a machine past the eighth idle slot that
// starts running is held "visible" on the very delta that reports it.
it("holds a machine visible as soon as a fleet_delta reports it running, from the compact summary feed", () => {
  const levels = new Map<string, string>();
  const session = new FleetInterestSession("env-summary", "local", {
    openMachine: () => {},
    setMachineInterest: (machine, level) => void levels.set(machine.nodeId, level),
  });
  const node = (n: number) => `m${String(n).padStart(2, "0")}`;
  const peer = (n: number, running: number): FleetMachineSummary => ({
    machine: { nodeId: node(n), name: `Worker ${n}` },
    state: "online",
    running,
    waiting: 0,
  });
  const state = createFleetSummaryState();
  const apply = (frame: Parameters<typeof applyFleetSummaryFrame>[1]) => session.update(applyFleetSummaryFrame(state, frame)!.machines);
  try {
    apply({
      type: "fleet_summary",
      machines: [{ machine: { nodeId: "local", name: "Local" }, state: "online" }, ...Array.from({ length: 12 }, (_, n) => peer(n, 0))],
    });
    expect(levels.get("m10")).toBeUndefined();

    apply({ type: "fleet_delta", updated: [peer(10, 1)] });
    expect(levels.get("m10")).toBe("visible");
    expect(levels.get("m07")).toBe("summary");

    apply({ type: "fleet_delta", updated: [peer(10, 0)] });
    expect(levels.get("m10")).toBe("summary");
    expect(levels.get("m07")).toBe("visible");
  } finally {
    session.close();
  }
});
