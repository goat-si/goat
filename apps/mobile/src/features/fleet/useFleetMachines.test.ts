// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { FleetInterestSession, getMobileFleetSnapshots } from "@goat2/client/fleet-interest";
import { applyFleetSummaryFrame, createFleetSummaryState } from "@goat2/client";
import { COUNTER_SCENARIO, COUNTER_SCENARIO_LOCAL, COUNTER_SCENARIO_PEER } from "@goat2/client/testing/fleetCounters";
import {
  EnvironmentId,
  ProjectId,
  ProviderInstanceId,
  RunId,
  ThreadId,
  type OrchestrationV2ThreadShell,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import { Atom, AtomRegistry } from "effect/reactivity";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => {
  const accessedIndexEnvs = new Set<string>();
  const threadShellsAtomGetter = vi.fn(() => {
    throw new Error("Unbounded environmentThreadShells.threadShellsAtom must never be read");
  });

  return {
    accessedIndexEnvs,
    threadShellsAtomGetter,
    liveMachineIdsAtom: null as unknown as Atom.Writable<
      ReadonlyArray<EnvironmentId>,
      ReadonlyArray<EnvironmentId>
    >,
    summaryAtom: null as unknown as Atom.Writable<
      {
        readonly count: number;
        readonly refs: ReadonlyArray<{
          readonly environmentId: EnvironmentId;
          readonly threadId: ThreadId;
        }>;
      },
      {
        readonly count: number;
        readonly refs: ReadonlyArray<{
          readonly environmentId: EnvironmentId;
          readonly threadId: ThreadId;
        }>;
      }
    >,
    threadIndexByEnv: new Map<
      string,
      Atom.Writable<
        ReadonlyMap<ThreadId, OrchestrationV2ThreadShell>,
        ReadonlyMap<ThreadId, OrchestrationV2ThreadShell>
      >
    >(),
    environmentThreadIndexAtom: null as unknown as (
      environmentId: EnvironmentId,
    ) => Atom.Writable<
      ReadonlyMap<ThreadId, OrchestrationV2ThreadShell>,
      ReadonlyMap<ThreadId, OrchestrationV2ThreadShell>
    >,
    workspaceEnvironments: [] as Array<{
      readonly environmentId: EnvironmentId;
      readonly environmentLabel: string;
      readonly connectionState: string;
      readonly isEnabled: boolean;
    }>,
    hotShellSnapshotAtom: null as unknown as Atom.Writable<
      import("../../persistence/hot-shell-store").HotShellSnapshot | null,
      import("../../persistence/hot-shell-store").HotShellSnapshot | null
    >,
  };
});

vi.mock("../../state/threads", async () => {
  const { Atom: EffectAtom } = await import("effect/reactivity");
  mocks.liveMachineIdsAtom = EffectAtom.make<ReadonlyArray<EnvironmentId>>([]);
  mocks.hotShellSnapshotAtom = EffectAtom.make<
    import("../../persistence/hot-shell-store").HotShellSnapshot | null
  >(null);
  mocks.summaryAtom = EffectAtom.make<{
    readonly count: number;
    readonly refs: ReadonlyArray<{
      readonly environmentId: EnvironmentId;
      readonly threadId: ThreadId;
    }>;
  }>({ count: 0, refs: [] });
  mocks.environmentThreadIndexAtom = (environmentId: EnvironmentId) => {
    const key = String(environmentId);
    mocks.accessedIndexEnvs.add(key);
    let atom = mocks.threadIndexByEnv.get(key);
    if (!atom) {
      atom = EffectAtom.make<ReadonlyMap<ThreadId, OrchestrationV2ThreadShell>>(new Map());
      mocks.threadIndexByEnv.set(key, atom);
    }
    return atom;
  };
  return {
    decisionInbox: {
      summaryAtom: mocks.summaryAtom,
    },
    hotShellSnapshotAtom: mocks.hotShellSnapshotAtom,
    steadyLiveMachineIdsAtom: mocks.liveMachineIdsAtom,
    environmentThreadShells: {
      get threadShellsAtom() {
        return mocks.threadShellsAtomGetter();
      },
      environmentThreadIndexAtom: mocks.environmentThreadIndexAtom,
    },
  };
});

vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: mocks.workspaceEnvironments }),
}));

import {
  HOT_SHELL_SCHEMA_VERSION,
  resetHotShellStoreForTests,
} from "../../persistence/hot-shell-store";
import { MAX_LIVE_MACHINES } from "../../state/steadyShells";
import {
  buildFleetMachineSummaries,
  computeFleetCounts,
  filterAndSortFleetMachines,
  selectFleetMachine,
  type FleetMachineSummary,
} from "./fleetModel";
import { remoteMachineKey } from "./threadMachine";
import {
  applyHotShellSummariesToNonLiveMachines,
  createBoundedFleetThreadShellsAtom,
  createFleetHostCounters,
  fleetSnapshotEnvironments,
  useFleetMachines,
} from "./useFleetMachines";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

it("lists fleet peers even without cards and uses their own online states", () => {
  const environmentId = EnvironmentId.make("paired");
  const machines = buildFleetMachineSummaries(fleetSnapshotEnvironments(
    [
      { environmentId, label: "Paired", connectionState: "connected" },
      { environmentId: remoteMachineKey(environmentId, "b"), label: "Stale", connectionState: "connected" },
    ],
    [{ environmentId, localNodeId: "paired", machines: [
      { status: { machine: { nodeId: "paired", name: "Paired" }, state: "online" } },
      { status: { machine: { nodeId: "a", name: "Alpha" }, state: "online" } },
      { status: { machine: { nodeId: "b", name: "Beta" }, state: "offline" } },
    ] }],
  ));
  expect(machines).toMatchObject([
    { label: "Paired", status: "online" },
    { label: "Beta", status: "offline" },
    { label: "Alpha", status: "online" },
  ]);
});

// #4438: a machine its hub hides leaves the phone's machine list, also when the phone remembered it before.
it("leaves out a machine its hub hides", () => {
  const environmentId = EnvironmentId.make("paired");
  const machines = buildFleetMachineSummaries(fleetSnapshotEnvironments(
    [
      { environmentId, label: "Paired", connectionState: "connected" },
      { environmentId: remoteMachineKey(environmentId, "b"), label: "Retired", connectionState: "connected" },
    ],
    [{ environmentId, localNodeId: "paired", machines: [
      { status: { machine: { nodeId: "paired", name: "Paired" }, state: "online" } },
      { status: { machine: { nodeId: "a", name: "Alpha" }, state: "online" } },
      { status: { machine: { nodeId: "b", name: "Retired" }, state: "offline", hidden: true } },
    ] }],
  ));
  expect(machines.map((m) => m.label).sort()).toEqual(["Alpha", "Paired"]);
});

// #4778: a machine switched Off here still arrives as online while Pen sees it; this host keeps no link to it.
it("reads a machine switched Off here as switched off, offline in the counts and without its stale host counts", () => {
  const environmentId = EnvironmentId.make("paired");
  const machines = buildFleetMachineSummaries(fleetSnapshotEnvironments(
    [{ environmentId, label: "Paired", connectionState: "connected" }],
    [{ environmentId, localNodeId: "paired", machines: [
      { status: { machine: { nodeId: "paired", name: "Paired" }, state: "online" } },
      { status: { machine: { nodeId: "a", name: "Alpha" }, state: "online", enabled: true } },
      { status: { machine: { nodeId: "b", name: "Laptop" }, state: "online", enabled: false }, work: { running: 2, attention: 1, agents: [] } },
    ] } as never],
    createFleetHostCounters(),
  ));
  const laptop = machines.find((m) => m.label === "Laptop");
  expect(laptop).toMatchObject({ status: "switched_off", runningCount: 0, waitingCount: 0 });
  expect(laptop?.hostCounted).toBeUndefined();
  expect(machines.find((m) => m.label === "Alpha")?.status).toBe("online");
  expect(computeFleetCounts(machines)).toMatchObject({ online: 2, offline: 1, needsYou: 0 });
  expect(filterAndSortFleetMachines(machines, { query: "", filter: "offline" }).map((m) => m.label)).toEqual(["Laptop"]);
  expect(filterAndSortFleetMachines(machines, { query: "", filter: "online" }).map((m) => m.label)).not.toContain("Laptop");
});

// Fleet of 100 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md M1): a remote machine whose threads are not loaded
// on the phone still shows the running and waiting counts its host maintains (FleetMachineWork), and loaded threads
// never lower them.
it("shows each of 100 fleet machines' host-maintained running and waiting counts without its threads loaded", () => {
  const environmentId = EnvironmentId.make("paired");
  const machines = [
    { status: { machine: { nodeId: "paired", name: "Paired" }, state: "online" } },
    ...Array.from({ length: 100 }, (_, n) => ({
      status: { machine: { nodeId: "m" + String(n).padStart(3, "0"), name: "Worker " + n }, state: "online" },
      work: { running: n >= 90 ? 2 : 0, attention: n >= 95 ? 1 : 0, agents: [] },
    })),
  ];
  const summaries = buildFleetMachineSummaries(
    fleetSnapshotEnvironments(
      [{ environmentId, label: "Paired", connectionState: "connected" }],
      [{ environmentId, localNodeId: "paired", machines } as never],
    ),
  );
  const byLabel = new Map(summaries.map((s) => [s.label, s]));
  expect(summaries).toHaveLength(101);
  expect(byLabel.get("Worker 92")).toMatchObject({ runningCount: 2, waitingCount: 0 });
  expect(byLabel.get("Worker 97")).toMatchObject({ runningCount: 2, waitingCount: 1 });
  expect(byLabel.get("Worker 10")).toMatchObject({ runningCount: 0, waitingCount: 0 });
});

// P0-A (subscribe_fleet_summary work drop): the compact summary feed's counts reach the phone's machine rows, and a
// fleet_delta that flips a machine to running updates its row on that delta.
it("shows host counts from the compact fleet summary feed and its deltas", () => {
  const environmentId = EnvironmentId.make("paired");
  const state = createFleetSummaryState();
  const sent: string[] = [];
  const fleet = new FleetInterestSession("paired", "paired", {
    openMachine: () => {},
    setMachineInterest: (machine, level) => void sent.push(`${machine.nodeId}:${level}`),
  });
  const peer = (n: number, running: number, waiting?: number) => ({
    machine: { nodeId: "m" + String(n).padStart(2, "0"), name: "Worker " + n },
    state: "online" as const,
    running,
    ...(waiting === undefined ? {} : { waiting }),
  });
  const rows = () => {
    const snapshot = getMobileFleetSnapshots().find((s) => s.environmentId === "paired");
    const environments = fleetSnapshotEnvironments(
      [{ environmentId, label: "Paired", connectionState: "connected" }],
      snapshot ? [snapshot] : [],
    );
    return new Map(environments.map((env) => [env.label, env.hostCounts]));
  };
  try {
    fleet.update(
      applyFleetSummaryFrame(state, {
        type: "fleet_summary",
        machines: [{ machine: { nodeId: "paired", name: "Paired" }, state: "online" }, ...Array.from({ length: 12 }, (_, n) => peer(n, 0, 0))],
      })!.machines,
    );
    expect(rows().get("Worker 10")).toEqual({ running: 0, waiting: 0 });
    fleet.update(applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [peer(10, 1, 2)] })!.machines);
    expect(rows().get("Worker 10")).toEqual({ running: 1, waiting: 2 });
    expect(sent).toContain("m10:visible");
  } finally {
    fleet.close();
  }
});

// FLEET-P1-CLIENT-MONOTONIC-COUNTERS (Plane ①): a machine whose host maintains its counts shows exactly those counts.
// Loaded cards are neither a floor nor a ceiling under them, and the counter order (storeEpoch, counterSeq) decides
// which host update is newest.
describe("Plane ① authoritative host counts", () => {
  // The #4495 wire shape: ThreadCounters nested in work.counters / FleetMachineSummary.counters.
  const wireCounters = (tally: { running: number; attention: number; storeEpoch: string; counterSeq: number }) => ({
    ...tally,
    completed: 0,
    completedUnread: 0,
    failed: 0,
    total: tally.running + tally.attention,
  });
  const runningThread = (environmentId: EnvironmentId, id: string) => ({
    environmentId,
    id,
    archivedAt: null,
    deletedAt: null,
    runtime: {
      status: "running" as const,
      activeRunId: null,
      activityStartedAt: null,
      providerInstanceId: ProviderInstanceId.make("prov-1"),
      providerName: null,
      lastError: null,
      updatedAt: "2026-12-08T00:00:00.000Z",
    },
  });
  const waitingThread = (environmentId: EnvironmentId, id: string) => ({
    environmentId,
    id,
    archivedAt: null,
    deletedAt: null,
    hasPendingApprovals: true,
  });

  it("drops to the host's running 0 when a run finishes while a stale loaded card still says running", () => {
    const id = EnvironmentId.make("p1-finished");
    const [summary] = buildFleetMachineSummaries(
      [{ environmentId: id, label: "Finished", connectionState: "connected", hostCounts: { running: 0, waiting: 0 } }],
      { threads: [runningThread(id, "t-stale-run"), waitingThread(id, "t-stale-wait")] },
    );
    expect(summary).toMatchObject({ runningCount: 0, waitingCount: 0 });
  });

  it("keeps the host's counts when a link detaches or loaded cards over-count", () => {
    const id = EnvironmentId.make("p1-detach");
    const env = { environmentId: id, label: "Detach", connectionState: "connected", hostCounts: { running: 2, waiting: 1 } };
    const [detached] = buildFleetMachineSummaries([env], { threads: [] });
    expect(detached).toMatchObject({ runningCount: 2, waitingCount: 1 });
    const [overCounted] = buildFleetMachineSummaries([env], {
      threads: [runningThread(id, "a"), runningThread(id, "b"), runningThread(id, "c")],
    });
    expect(overCounted).toMatchObject({ runningCount: 2, waitingCount: 1 });
  });

  it("does not let a cached hot-shell count lift a machine whose host reports 0", () => {
    const id = EnvironmentId.make("p1-hot-shell");
    const summaries = buildFleetMachineSummaries([
      { environmentId: id, label: "Hot", connectionState: "connected", hostCounts: { running: 0, waiting: 0 } },
    ]);
    const merged = applyHotShellSummariesToNonLiveMachines(summaries, {
      liveMachineIds: new Set(),
      hotShellSnapshot: {
        schemaVersion: HOT_SHELL_SCHEMA_VERSION,
        savedAt: 0,
        lastRoute: null,
        activeMachineId: null,
        machines: [
          { id: String(id), name: "Hot", status: "sleeping", route: "via-home", waiting: 2, running: 3, unread: 0, lastActivityMs: 0, summarySeq: 1 },
        ],
        cards: [],
        pinnedBots: [],
        inboxCounts: { needsYou: 0, unread: 0, pendingApprovals: 0 },
        cursors: {},
        composerDrafts: {},
        outboxCount: 0,
      },
    });
    expect(merged[0]).toMatchObject({ runningCount: 0, waitingCount: 0 });
  });

  it("does not let a cached hot-shell count come back on a machine switched Off on its hub (#4778)", () => {
    const id = EnvironmentId.make("p1-switched-off");
    const summaries = buildFleetMachineSummaries([{ environmentId: id, label: "Laptop", connectionState: "switched_off" }]);
    const merged = applyHotShellSummariesToNonLiveMachines(summaries, {
      liveMachineIds: new Set(),
      hotShellSnapshot: {
        schemaVersion: HOT_SHELL_SCHEMA_VERSION,
        savedAt: 0,
        lastRoute: null,
        activeMachineId: null,
        machines: [
          { id: String(id), name: "Laptop", status: "online", route: "via-home", waiting: 2, running: 3, unread: 0, lastActivityMs: 0, summarySeq: 1 },
        ],
        cards: [],
        pinnedBots: [],
        inboxCounts: { needsYou: 0, unread: 0, pendingApprovals: 0 },
        cursors: {},
        composerDrafts: {},
        outboxCount: 0,
      },
    });
    expect(merged[0]).toMatchObject({ status: "switched_off", runningCount: 0, waitingCount: 0 });
  });

  it("counts nothing loaded on the phone for a machine switched Off on its hub, and keeps it switched off (#4778)", () => {
    const id = EnvironmentId.make("p1-switched-off-loaded");
    const [laptop] = buildFleetMachineSummaries([{ environmentId: id, label: "Laptop", connectionState: "switched_off" }], {
      inboxRefs: [{ environmentId: id, threadId: "t-ask" }],
      offlineEnvironmentIds: new Set([String(id)]),
    });
    expect(laptop).toMatchObject({ status: "switched_off", runningCount: 0, waitingCount: 0 });
  });

  it("never regresses to an out-of-order lower counterSeq and adopts a new storeEpoch", () => {
    const environmentId = EnvironmentId.make("p1-seq");
    const hostCounts = (work: { running: number; attention: number; storeEpoch: string; counterSeq: number }) => {
      const environments = fleetSnapshotEnvironments(
        [{ environmentId, label: "Paired", connectionState: "connected" }],
        [{
          environmentId: String(environmentId),
          localNodeId: "paired",
          machines: [
            { status: { machine: { nodeId: "paired", name: "Paired" }, state: "online" } },
            { status: { machine: { nodeId: "w1", name: "Worker" }, state: "online" }, work: { agents: [], running: work.running, attention: work.attention, counters: wireCounters(work) } },
          ],
        } as never],
      );
      return environments.find((env) => env.label === "Worker")?.hostCounts;
    };
    expect(hostCounts({ running: 3, attention: 1, storeEpoch: "e1", counterSeq: 7 })).toMatchObject({ running: 3, waiting: 1 });
    expect(hostCounts({ running: 1, attention: 0, storeEpoch: "e1", counterSeq: 6 })).toMatchObject({ running: 3, waiting: 1 });
    expect(hostCounts({ running: 2, attention: 0, storeEpoch: "e1", counterSeq: 7 })).toMatchObject({ running: 2, waiting: 0 });
    expect(hostCounts({ running: 0, attention: 0, storeEpoch: "e2", counterSeq: 1 })).toMatchObject({ running: 0, waiting: 0 });
    expect(hostCounts({ running: 4, attention: 0, storeEpoch: "e2", counterSeq: 2 })).toMatchObject({ running: 4, waiting: 0 });
  });

  it("makes 0 count changes over 1,000 link attach/detach cycles with constant host counts", () => {
    const environmentId = EnvironmentId.make("p1-cycles");
    const workerKey = remoteMachineKey(environmentId, "w1");
    const attachedThreads = [
      runningThread(workerKey, "r1"),
      runningThread(workerKey, "r2"),
      runningThread(workerKey, "r3"),
      waitingThread(workerKey, "w1"),
      waitingThread(workerKey, "w2"),
    ];
    let previous: string | null = null;
    let changes = 0;
    for (let cycle = 0; cycle < 2_000; cycle += 1) {
      const attached = cycle % 2 === 0;
      const summaries = buildFleetMachineSummaries(
        fleetSnapshotEnvironments(
          [{ environmentId, label: "Paired", connectionState: "connected" }],
          [{
            environmentId: String(environmentId),
            localNodeId: "paired",
            machines: [
              { status: { machine: { nodeId: "paired", name: "Paired" }, state: "online" } },
              { status: { machine: { nodeId: "w1", name: "Worker" }, state: "online" }, work: { running: 2, attention: 1, agents: [] } },
            ],
          } as never],
        ),
        { threads: attached ? attachedThreads : [] },
      );
      const worker = summaries.find((s) => s.label === "Worker")!;
      const key = worker.runningCount + "/" + worker.waitingCount;
      if (previous !== null && key !== previous) changes += 1;
      previous = key;
    }
    expect(previous).toBe("2/1");
    expect(changes).toBe(0);
  });

  it("uses the paired host's own work counts for its row, whatever its loaded cards say", () => {
    const environmentId = EnvironmentId.make("p1-local");
    const paired = (work: { running: number; attention: number }, threads: ReadonlyArray<ReturnType<typeof runningThread>>) =>
      buildFleetMachineSummaries(
        fleetSnapshotEnvironments(
          [{ environmentId, label: "Paired", connectionState: "connected" }],
          [{
            environmentId: String(environmentId),
            localNodeId: "paired",
            machines: [{ status: { machine: { nodeId: "paired", name: "Paired" }, state: "online" }, work: { ...work, agents: [] } }],
          } as never],
        ),
        { threads },
      ).find((s) => s.label === "Paired");
    expect(paired({ running: 0, attention: 0 }, [runningThread(environmentId, "stale")])).toMatchObject({ runningCount: 0, waitingCount: 0, hostCounted: true });
    expect(paired({ running: 2, attention: 1 }, [])).toMatchObject({ runningCount: 2, waitingCount: 1 });
  });

  it("orders host counts from the compact summary feed by counterSeq, sequence-only frames included", () => {
    const environmentId = EnvironmentId.make("p1-feed");
    const state = createFleetSummaryState();
    const fleet = new FleetInterestSession("p1-feed", "paired", { openMachine: () => {}, setMachineInterest: () => {} });
    const worker = (running: number, counterSeq: number) =>
      ({
        machine: { nodeId: "w1", name: "Worker" },
        state: "online" as const,
        running,
        waiting: 0,
        counters: wireCounters({ running, attention: 0, storeEpoch: "e1", counterSeq }),
      });
    const row = () => {
      const snapshot = getMobileFleetSnapshots().find((s) => s.environmentId === "p1-feed");
      return buildFleetMachineSummaries(
        fleetSnapshotEnvironments([{ environmentId, label: "Paired", connectionState: "connected" }], snapshot ? [snapshot] : []),
      ).find((s) => s.label === "Worker");
    };
    try {
      fleet.update(
        applyFleetSummaryFrame(state, {
          type: "fleet_summary",
          machines: [{ machine: { nodeId: "paired", name: "Paired" }, state: "online" }, worker(0, 5)],
        })!.machines,
      );
      expect(row()).toMatchObject({ runningCount: 0 });
      fleet.update(applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [worker(0, 10)] })!.machines);
      expect(row()).toMatchObject({ runningCount: 0 });
      fleet.update(applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [worker(1, 7)] })!.machines);
      expect(row()).toMatchObject({ runningCount: 0 });
      fleet.update(applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [worker(3, 11)] })!.machines);
      expect(row()).toMatchObject({ runningCount: 3 });
    } finally {
      fleet.close();
    }
  });

  it("drops the counters of machines that leave the fleet", () => {
    const environmentId = EnvironmentId.make("p1-prune");
    const counters = createFleetHostCounters();
    const machine = (nodeId: string) => ({
      status: { machine: { nodeId, name: nodeId }, state: "online" },
      work: { running: 1, attention: 0, agents: [] },
    });
    const keys = (machines: ReadonlyArray<ReturnType<typeof machine>>) => {
      fleetSnapshotEnvironments(
        [{ environmentId, label: "Paired", connectionState: "connected" }],
        [{ environmentId: String(environmentId), localNodeId: "paired", machines: [machine("paired"), ...machines] } as never],
        counters,
      );
      return [...counters.store.entries()].map(([key]) => key).sort();
    };
    expect(keys([machine("a"), machine("b")])).toEqual(
      ["p1-prune", String(remoteMachineKey(environmentId, "a")), String(remoteMachineKey(environmentId, "b"))].sort(),
    );
    expect(keys([machine("a")])).toEqual(["p1-prune", String(remoteMachineKey(environmentId, "a"))].sort());
  });

  it("orders a burst of feed frames that arrive between two renders", () => {
    const environmentId = EnvironmentId.make("p1-burst");
    const state = createFleetSummaryState();
    const fleet = new FleetInterestSession("p1-burst", "paired", { openMachine: () => {}, setMachineInterest: () => {} });
    const worker = (running: number, counterSeq: number) =>
      ({
        machine: { nodeId: "w1", name: "Worker" },
        state: "online" as const,
        running,
        waiting: 0,
        counters: wireCounters({ running, attention: 0, storeEpoch: "e1", counterSeq }),
      });
    const row = () => {
      const snapshot = getMobileFleetSnapshots().find((s) => s.environmentId === "p1-burst");
      return buildFleetMachineSummaries(
        fleetSnapshotEnvironments([{ environmentId, label: "Paired", connectionState: "connected" }], snapshot ? [snapshot] : []),
      ).find((s) => s.label === "Worker");
    };
    try {
      fleet.update(
        applyFleetSummaryFrame(state, {
          type: "fleet_summary",
          machines: [{ machine: { nodeId: "paired", name: "Paired" }, state: "online" }, worker(2, 5)],
        })!.machines,
      );
      expect(row()).toMatchObject({ runningCount: 2 });
      // No render between these frames: the stale seq 7 must not win over the seq 10 it never saw rendered.
      fleet.update(applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [worker(0, 10)] })!.machines);
      fleet.update(applyFleetSummaryFrame(state, { type: "fleet_delta", updated: [worker(1, 7)] })!.machines);
      expect(row()).toMatchObject({ runningCount: 0 });
    } finally {
      fleet.close();
    }
  });
});

// FLEET-WIRE-1 (#4495): the shared wire scenario through the phone's whole path (fleet session, counter store, machine
// rows). Web replays the same frames (apps/web sidebarStatusCounts.test.ts), so both show the same counts at every
// (storeEpoch, counterSeq). Attaching or detaching the peer's link (its loaded cards) never moves them.
describe("host ThreadCounters on the phone's machine rows", () => {
  const peerThread = (environmentId: EnvironmentId, id: string, running: boolean) =>
    running
      ? {
          environmentId,
          id,
          archivedAt: null,
          deletedAt: null,
          runtime: {
            status: "running" as const,
            activeRunId: null,
            activityStartedAt: null,
            providerInstanceId: ProviderInstanceId.make("prov-1"),
            providerName: null,
            lastError: null,
            updatedAt: "2026-12-08T00:00:00.000Z",
          },
        }
      : { environmentId, id, archivedAt: null, deletedAt: null, hasPendingApprovals: true };

  it("shows the scenario's counts after every frame, links attached or detached", () => {
    const environmentId = EnvironmentId.make("wire1-scenario");
    const peerKey = remoteMachineKey(environmentId, COUNTER_SCENARIO_PEER.nodeId);
    const loaded = [peerThread(peerKey, "r1", true), peerThread(peerKey, "r2", true), peerThread(peerKey, "r3", true), peerThread(peerKey, "w1", false)];
    const counters = createFleetHostCounters();
    const state = createFleetSummaryState();
    const fleet = new FleetInterestSession("wire1-scenario", COUNTER_SCENARIO_LOCAL.nodeId, { openMachine: () => {}, setMachineInterest: () => {} });
    const peerRow = (attached: boolean) => {
      const snapshot = getMobileFleetSnapshots().find((s) => s.environmentId === "wire1-scenario");
      return buildFleetMachineSummaries(
        fleetSnapshotEnvironments([{ environmentId, label: "Paired", connectionState: "connected" }], snapshot ? [snapshot] : [], counters),
        { threads: attached ? loaded : [] },
      ).find((s) => s.label === COUNTER_SCENARIO_PEER.name);
    };
    try {
      for (const step of COUNTER_SCENARIO) {
        fleet.update(applyFleetSummaryFrame(state, step.frame)!.machines);
        const { storeEpoch, counterSeq, running, attention, completed, completedUnread, failed, total } = step.expected;
        for (const attached of [true, false, true]) {
          expect(peerRow(attached), step.label).toMatchObject({
            runningCount: running,
            waitingCount: attention,
            hostCounted: true,
            hostCounts: { running, waiting: attention, completed, completedUnread, failed, total, storeEpoch, counterSeq },
          });
        }
      }
    } finally {
      fleet.close();
    }
  });
});

function makeWireThreadShell(input: {
  readonly id: string;
  readonly status: "idle" | "running" | "waiting";
  readonly withApproval?: boolean;
}): OrchestrationV2ThreadShell {
  const now = DateTime.makeUnsafe("2026-12-01T15:00:00.000Z");
  const isActive = input.status === "running" || input.status === "waiting";
  return {
    id: ThreadId.make(input.id),
    projectId: ProjectId.make("proj-1"),
    title: `Thread ${input.id}`,
    modelSelection: {
      instanceId: ProviderInstanceId.make("prov-1"),
      model: "gpt-5",
    },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    latestTurnId: null,
    latestRunId: isActive ? RunId.make("run-1") : null,
    activeRunId: isActive ? RunId.make("run-1") : null,
    activeProviderThreadId: null,
    providerInstanceId: ProviderInstanceId.make("prov-1"),
    status: input.status,
    activityRunStatus: isActive ? input.status : null,
    createdAt: now,
    updatedAt: now,
    archivedAt: null,
    deletedAt: null,
    pinnedAt: null,
    lastVisitedAt: null,
    latestUserMessageAt: null,
    forkedFrom: null,
    settledOverride: null,
    settledAt: null,
    itemCount: 1,
    visibleItemCount: 1,
    latestVisibleMessage: null,
    hasActionableProposedPlan: false,
    pendingRuntimeRequest: input.withApproval
      ? {
          requestId: "req-1" as never,
          kind: "approval",
          title: "Allow command",
        }
      : null,
    lineage: {
      parentThreadId: null,
      relationshipToParent: null,
      rootThreadId: null,
    },
    createdBy: "user",
    creationSource: "mobile",
  } as unknown as OrchestrationV2ThreadShell;
}

describe("useFleetMachines bounded fan-in", () => {
  beforeEach(() => {
    mocks.accessedIndexEnvs.clear();
    mocks.threadShellsAtomGetter.mockClear();
    mocks.threadIndexByEnv.clear();
    mocks.workspaceEnvironments = [];
    resetHotShellStoreForTests();
  });

  it("reacts to live fleet snapshots without needing a remote thread", () => {
    const registry = AtomRegistry.make();
    const environmentId = EnvironmentId.make("paired");
    mocks.workspaceEnvironments = [{ environmentId, environmentLabel: "Paired", connectionState: "connected", isEnabled: true }];
    let rendered: ReadonlyArray<FleetMachineSummary> = [];
    function Probe() { rendered = useFleetMachines(); return null; }
    const root = createRoot(document.createElement("div"));
    const interests: string[] = [];
    const fleet = new FleetInterestSession("paired", "paired", {
      openMachine: () => {},
      setMachineInterest: (machine, level) => interests.push(`${machine.nodeId}:${level}`),
    });
    act(() => { root.render(createElement(RegistryContext.Provider, { value: registry }, createElement(Probe))); });
    act(() => { fleet.update([{ status: { machine: { nodeId: "remote", name: "Remote" }, state: "online" } }]); });
    expect(rendered).toMatchObject([{ label: "Paired", status: "online" }, { label: "Remote", status: "online" }]);
    act(() => { selectFleetMachine(remoteMachineKey(environmentId, "remote")); });
    expect(interests).toEqual(["remote:visible", "remote:focus"]);
    act(() => { fleet.update([{ status: { machine: { nodeId: "remote", name: "Remote" }, state: "offline" } }]); });
    expect(rendered[1]).toMatchObject({ label: "Remote", status: "offline" });
    act(() => fleet.close());
    expect(rendered[1]).toMatchObject({ label: "Remote", status: "offline" });
    const next = new FleetInterestSession("paired", "paired", { openMachine: () => {}, setMachineInterest: () => {} });
    act(() => next.update([]));
    expect(rendered).toHaveLength(1);
    act(() => next.close());
    act(() => { selectFleetMachine(null); fleet.close(); root.unmount(); });
  });

  it("never synthesizes a hidden machine from an old shell after a live answer", () => {
    const id = EnvironmentId.make("paired");
    const registry = AtomRegistry.make();
    mocks.workspaceEnvironments = [{ environmentId: id, environmentLabel: "Paired", connectionState: "connected", isEnabled: true }];
    let rendered: ReadonlyArray<FleetMachineSummary> = [];
    const thread = { environmentId: id, id: "t", source: { remoteMachine: { nodeId: "r", name: "Hidden" } } };
    function Probe() { rendered = useFleetMachines({ extraThreads: [thread as never] }); return null; }
    const root = createRoot(document.createElement("div"));
    const fleet = new FleetInterestSession("paired", "paired", { openMachine: () => {}, setMachineInterest: () => {} });
    try {
      act(() => fleet.update([{ status: { machine: { nodeId: "r", name: "Hidden" }, state: "offline", hidden: true } }]));
      act(() => root.render(createElement(RegistryContext.Provider, { value: registry }, createElement(Probe))));
      expect(rendered.map((row) => row.label)).toEqual(["Paired"]);
    } finally {
      act(() => { root.unmount(); fleet.close(); });
    }
  });

  it("reopens saved peers as offline without a socket and removes them on revoke", async () => {
    const { installDisplayStore, displayStore: previous } = await import("../../persistence/pairedDisplayCache");
    const { createMemoryKvBackend } = await import("../../persistence/hot-shell-store");
    expect(previous).toBeUndefined();
    const stop = installDisplayStore({ kv: createMemoryKvBackend(), scopes: async () => ["pair"],
      now: Date.now, seal: async (s) => s, open: async (s) => s });
    const { displayStore, clearDisplayData } = await import("../../persistence/pairedDisplayCache");
    const id = EnvironmentId.make("paired");
    const registry = AtomRegistry.make();
    mocks.workspaceEnvironments = [{ environmentId: id, environmentLabel: "Paired", connectionState: "connecting", isEnabled: true }];
    let rows: ReadonlyArray<FleetMachineSummary> = [];
    function Probe() { rows = useFleetMachines(); return null; }
    const root = createRoot(document.createElement("div"));
    try {
      await displayStore!.write(id, "fleet", JSON.stringify([{ nodeId: "r", name: "Remote", off: false }]));
      await act(async () => root.render(createElement(RegistryContext.Provider, { value: registry }, createElement(Probe))));
      expect(rows[1]).toMatchObject({ label: "Remote", status: "offline", waitingCount: 0 });
      await act(async () => clearDisplayData(id));
      expect(rows).toHaveLength(1);
    } finally {
      act(() => root.unmount());
      stop();
    }
  });

  it("caps thread-index fan-in strictly at MAX_LIVE_MACHINES (3) even when 30 machines exist", () => {
    const registry = AtomRegistry.make();
    const allIds = Array.from({ length: 30 }, (_, index) =>
      EnvironmentId.make(`machine-${String(index + 1).padStart(2, "0")}`),
    );
    const liveIdsAtom = Atom.make<ReadonlyArray<EnvironmentId>>(allIds);
    const touched: string[] = [];
    const indexByEnv = new Map<string, Atom.Atom<ReadonlyMap<ThreadId, OrchestrationV2ThreadShell>>>();
    for (const id of allIds) {
      const thread = makeWireThreadShell({ id: `t-${String(id)}`, status: "running" });
      indexByEnv.set(String(id), Atom.make(new Map([[thread.id, thread]])));
    }

    const boundedAtom = createBoundedFleetThreadShellsAtom({
      liveMachineIdsAtom: liveIdsAtom,
      environmentThreadIndexAtom: (envId) => {
        touched.push(String(envId));
        return indexByEnv.get(String(envId)) ?? Atom.make(new Map());
      },
      maxLiveMachines: MAX_LIVE_MACHINES,
    });

    const result = registry.get(boundedAtom);
    expect(result.liveMachineIds).toEqual(allIds.slice(0, MAX_LIVE_MACHINES));
    expect(touched).toHaveLength(MAX_LIVE_MACHINES);
    expect(result.threads).toHaveLength(MAX_LIVE_MACHINES);
  });

  it("reads <= MAX_LIVE_MACHINES live indexes, merges decisionInbox refs across all machines, and uses hot-shell summaries for non-live machines without ever touching threadShellsAtom", () => {
    const registry = AtomRegistry.make();
    const allIds = Array.from({ length: 10 }, (_, index) =>
      EnvironmentId.make(`machine-${String(index + 1).padStart(2, "0")}`),
    );
    mocks.workspaceEnvironments = allIds.map((environmentId, index) => ({
      environmentId,
      environmentLabel: `Host ${index + 1}`,
      connectionState: "connected",
      isEnabled: true,
    }));

    // Only 3 live machines (1, 2, 3) are in the live window
    registry.set(mocks.liveMachineIdsAtom, allIds.slice(0, 3));
    const m1Thread = makeWireThreadShell({ id: "t-live-1", status: "running" });
    registry.set(
      mocks.environmentThreadIndexAtom(allIds[0]!),
      new Map([[m1Thread.id, m1Thread]]),
    );
    // Machine 2 has 0 live running threads even if hot-shell had a stale running count
    registry.set(mocks.environmentThreadIndexAtom(allIds[1]!), new Map());
    registry.set(mocks.environmentThreadIndexAtom(allIds[2]!), new Map());
    mocks.accessedIndexEnvs.clear();

    // Waiting ref on non-live machine 8 comes from lightweight decisionInbox.summaryAtom
    registry.set(mocks.summaryAtom, {
      count: 1,
      refs: [{ environmentId: allIds[7]!, threadId: ThreadId.make("t-wait-8") }],
    });

    // Hot-shell snapshot atom carries compact cached running/waiting summaries for non-live machines
    registry.set(mocks.hotShellSnapshotAtom, {
      schemaVersion: HOT_SHELL_SCHEMA_VERSION,
      savedAt: Date.now(),
      lastRoute: null,
      activeMachineId: String(allIds[0]!),
      machines: [
        {
          id: String(allIds[1]!),
          name: "Host 2",
          status: "online",
          route: "direct",
          waiting: 0,
          running: 4, // Stale for live machine 2 — must NOT override live 0
          unread: 0,
          lastActivityMs: 0,
          summarySeq: 1,
        },
        {
          id: String(allIds[5]!),
          name: "Host 6",
          status: "sleeping",
          route: "via-home",
          waiting: 1,
          running: 2, // Compact summary for non-live machine 6
          unread: 0,
          lastActivityMs: 0,
          summarySeq: 1,
        },
      ],
      cards: [],
      pinnedBots: [],
      inboxCounts: { needsYou: 2, unread: 0, pendingApprovals: 1 },
      cursors: {},
      composerDrafts: {},
      outboxCount: 0,
    });

    let renderedSummaries: ReadonlyArray<FleetMachineSummary> = [];
    function Probe() {
      renderedSummaries = useFleetMachines();
      return null;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        createElement(RegistryContext.Provider, { value: registry }, createElement(Probe)),
      );
    });

    // Never accessed unbounded threadShellsAtom!
    expect(mocks.threadShellsAtomGetter).not.toHaveBeenCalled();
    // Accessed at most MAX_LIVE_MACHINES (3) per-machine thread indexes out of 10 machines
    expect(mocks.accessedIndexEnvs.size).toBeLessThanOrEqual(MAX_LIVE_MACHINES);
    expect([...mocks.accessedIndexEnvs].sort()).toEqual(["machine-01", "machine-02", "machine-03"]);

    const byId = new Map(renderedSummaries.map((m) => [String(m.environmentId), m]));
    // Live machine 1: runningCount from live thread index
    expect(byId.get("machine-01")?.runningCount).toBe(1);
    // Live machine 2: live index has 0 running -> stale hot-shell running=4 is NOT applied
    expect(byId.get("machine-02")?.runningCount).toBe(0);
    // Non-live machine 6: compact cached counts from hot-shell snapshot
    expect(byId.get("machine-06")?.runningCount).toBe(2);
    expect(byId.get("machine-06")?.waitingCount).toBe(1);
    // Non-live machine 8: waiting count from decisionInbox.summaryAtom
    expect(byId.get("machine-08")?.waitingCount).toBe(1);

    // Updating hotShellSnapshotAtom reactively updates non-live counts without KV reads
    act(() => {
      registry.set(mocks.hotShellSnapshotAtom, {
        schemaVersion: HOT_SHELL_SCHEMA_VERSION,
        savedAt: Date.now(),
        lastRoute: null,
        activeMachineId: String(allIds[0]!),
        machines: [
          {
            id: String(allIds[5]!),
            name: "Host 6",
            status: "sleeping",
            route: "via-home",
            waiting: 0,
            running: 0,
            unread: 0,
            lastActivityMs: 0,
            summarySeq: 2,
          },
        ],
        cards: [],
        pinnedBots: [],
        inboxCounts: { needsYou: 1, unread: 0, pendingApprovals: 0 },
        cursors: {},
        composerDrafts: {},
        outboxCount: 0,
      });
    });
    const updatedById = new Map(renderedSummaries.map((m) => [String(m.environmentId), m]));
    expect(updatedById.get("machine-06")?.runningCount).toBe(0);
    expect(updatedById.get("machine-06")?.waitingCount).toBe(0);

    act(() => root.unmount());
  });

  it("applyHotShellSummariesToNonLiveMachines preserves reference identity when nothing changes", () => {
    const base: ReadonlyArray<FleetMachineSummary> = [
      {
        environmentId: EnvironmentId.make("m-1"),
        label: "M1",
        status: "online",
        waitingCount: 0,
        runningCount: 0,
      },
    ];
    const result = applyHotShellSummariesToNonLiveMachines(base, {
      liveMachineIds: new Set(["m-1"]),
      hotShellSnapshot: null,
    });
    expect(result).toBe(base);
  });

  it("applyHotShellSummariesToNonLiveMachines preserves authoritative Rust zero counts over stale snapshots", () => {
    const base: ReadonlyArray<FleetMachineSummary> = [
      {
        environmentId: EnvironmentId.make("m-rust-zero"),
        label: "Zero",
        status: "offline",
        waitingCount: 0,
        runningCount: 0,
      },
    ];
    const result = applyHotShellSummariesToNonLiveMachines(base, {
      liveMachineIds: new Set(),
      hotShellSnapshot: {
        schemaVersion: HOT_SHELL_SCHEMA_VERSION,
        savedAt: 1_700_000_000_000,
        lastRoute: null,
        activeMachineId: null,
        machines: [
          {
            id: "m-rust-zero",
            name: "Zero",
            status: "offline",
            route: "none",
            waiting: 9,
            running: 7,
            unread: 0,
            lastActivityMs: 0,
            summarySeq: 1,
          },
        ],
        cards: [],
        pinnedBots: [],
        inboxCounts: { needsYou: 0, unread: 0, pendingApprovals: 0 },
        cursors: {},
        composerDrafts: {},
        outboxCount: 0,
      },
      rustCountedIds: new Set(["m-rust-zero"]),
    });
    expect(result[0]?.waitingCount).toBe(0);
    expect(result[0]?.runningCount).toBe(0);
  });
});
