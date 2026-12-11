import { AVAILABLE_CONNECTION_STATE, PrimaryConnectionTarget, type SupervisorConnectionState } from "@goat2/client-runtime/connection";
import type { EnvironmentCatalogState } from "@goat2/client-runtime/state/connections";
import { EMPTY_SHELL_STATE, type EnvironmentShellState } from "@goat2/client-runtime/state/shell";
import { createEnvironmentThreadShellAtoms } from "@goat2/client-runtime/state/threads";
import { EnvironmentId, ProjectId, ThreadId, type OrchestrationV2ShellSnapshot } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { describe, expect, it } from "vite-plus/test";

import { makeRawThreadShell } from "../test-fixtures";
import { createScopedSteadyShellAtoms } from "./steadyShells";

const MACHINES = 25;
const THREADS = 6;
const LIVE = 3;
const RUNNING_PER_LIVE = 2;
const BATCH_MS = 250;
const SECONDS = 10;
const env = (i: number) => EnvironmentId.make(`machine-${i}`);
const BASE_MS = Date.parse("2026-12-04T00:00:00.000Z");

function snapshot(machine: number, tick: number): OrchestrationV2ShellSnapshot {
  return {
    schemaVersion: 1,
    snapshotSequence: tick + 1,
    projects: [],
    archivedThreads: [],
    threads: Array.from({ length: THREADS }, (_, n) => {
      const running = n < RUNNING_PER_LIVE && machine < LIVE;
      const at = DateTime.makeUnsafe(BASE_MS + (running ? tick * BATCH_MS : 0));
      return makeRawThreadShell({
        id: ThreadId.make(`m${machine}-t${n}`),
        projectId: ProjectId.make(`m${machine}-p`),
        title: `Machine ${machine} thread ${n}`,
        status: running ? "running" : "idle",
        latestVisibleMessage: running
          ? { id: `msg-${tick}` as never, role: "assistant", text: `streamed ${tick}`, updatedAt: at }
          : null,
        updatedAt: at,
      });
    }),
  };
}

describe("PERF-P1-06 split view measurement (25 machines / 150 threads)", () => {
  it("counts navigation thread list updates per second while 3 machines stream", () => {
    const registry = AtomRegistry.make();
    const entries = new Map(
      Array.from({ length: MACHINES }, (_, i) => [
        env(i),
        {
          target: new PrimaryConnectionTarget({
            environmentId: env(i),
            label: `Host ${i}`,
            httpBaseUrl: `https://h${i}.test`,
            wsBaseUrl: `wss://h${i}.test`,
          }),
          enabled: true,
          profile: Option.none(),
        },
      ] as const),
    );
    const catalogAtom = Atom.make<EnvironmentCatalogState>({ isReady: true, entries });
    const live = Atom.make<ReadonlyArray<EnvironmentId>>([env(0), env(1), env(2)]);
    const snapshots = Array.from({ length: MACHINES }, (_, i) => Atom.make<OrchestrationV2ShellSnapshot | null>(snapshot(i, 0)));
    const cached = Array.from({ length: MACHINES }, (_, i) => Atom.make<OrchestrationV2ShellSnapshot | null>(snapshot(i, 0)));
    const states = Array.from({ length: MACHINES }, () =>
      Atom.make<EnvironmentShellState>({ ...EMPTY_SHELL_STATE, status: "live", generation: 1 }),
    );
    const rowActions = Array.from({ length: MACHINES }, () => Atom.make(0));
    const conn = Array.from({ length: MACHINES }, () =>
      Atom.make<AsyncResult.AsyncResult<SupervisorConnectionState, never>>(AsyncResult.success(AVAILABLE_CONNECTION_STATE)),
    );
    const index = (id: EnvironmentId) => Number(String(id).split("-")[1]);
    const steady = createScopedSteadyShellAtoms({
      catalogValueAtom: catalogAtom,
      liveEnvironmentIdsAtom: live,
      snapshotAtom: (id) => snapshots[index(id)]!,
      cachedSnapshotAtom: (id) => cached[index(id)]!,
      shellStateAtom: (id) => states[index(id)]!,
      rowActionsAtom: (id) => rowActions[index(id)]!,
      connectionStateAtom: (id) => conn[index(id)]!,
    });
    const navigation = createEnvironmentThreadShellAtoms({
      catalogValueAtom: catalogAtom,
      snapshotAtom: steady.snapshotAtom,
    }).navigationThreadShellsAtom;

    let renders = 0;
    let notifications = 0;
    let recomputeMs = 0;
    let lastValue: unknown = undefined;
    const stop = registry.subscribe(navigation, () => {
      notifications += 1;
      const value = registry.get(navigation);
      if (value !== lastValue) renders += 1;
      lastValue = value;
    });
    lastValue = registry.get(navigation);
    expect(registry.get(navigation)).toHaveLength(MACHINES * THREADS);
    renders = 0;
    notifications = 0;
    // Each live machine flushes its coalesced card batch every 250 ms, phase-shifted per machine.
    const events: Array<{ at: number; machine: number; tick: number }> = [];
    for (let machine = 0; machine < LIVE; machine += 1)
      for (let tick = 1; tick <= (SECONDS * 1000) / BATCH_MS; tick += 1)
        events.push({ at: tick * BATCH_MS + machine * 83, machine, tick });
    events.sort((a, b) => a.at - b.at);
    let batchedRenders = 0;
    let sampled: unknown = registry.get(navigation);
    for (const event of events) {
      const started = performance.now();
      registry.set(snapshots[event.machine]!, snapshot(event.machine, event.tick));
      const value = registry.get(navigation);
      if (value !== sampled) batchedRenders += 1;
      sampled = value;
      recomputeMs += performance.now() - started;
    }
    stop();
    registry.dispose();
    console.log(
      "PERF-P1-06 split view",
      JSON.stringify({
        machines: MACHINES,
        threads: MACHINES * THREADS,
        liveMachines: LIVE,
        shellBatchesPerSecond: events.length / SECONDS,
        // useSyncExternalStore calls getSnapshot in every listener call: one list recompute each.
        listRecomputesPerSecond: renders / SECONDS,
        notificationsPerSecond: notifications / SECONDS,
        // React batches the synchronous notifications of one shell batch into one render.
        homeRendersPerSecond: batchedRenders / SECONDS,
        listRebuildMsPerUpdate: Number((recomputeMs / events.length).toFixed(3)),
      }),
    );
    // Guard for goat2_perf_mobile_fleet's coalescing: never more than one Home render per shell batch.
    expect(batchedRenders).toBeLessThanOrEqual(events.length);
    // ...and one navigation notification per snapshot set (each listener call recomputes the list in
    // useSyncExternalStore). Before PERF fleet slice 3: 6 per set, one per changed row and dependency path.
    expect(notifications).toBeLessThanOrEqual(events.length);
  });
});


describe("PERF fleet: GOAT 2 Home over push/1 (one home environment, 25 machines / 200 threads)", () => {
  // A GOAT 2 phone reads every machine's threads through its home host's one environment (includeRemote). push/1
  // batches card changes per 300 ms window; the reducer keeps the identity of unchanged rows (applyShellStreamEvents).
  it("notifies the navigation list at most once per snapshot set and renders Home at most once per batch", () => {
    const MACHINE_COUNT = 25;
    const PER_MACHINE = 8;
    const RUNNING = 12;
    const WINDOW_MS = 300;
    const DURATION_S = 20;
    const home = EnvironmentId.make("machine");
    const registry = AtomRegistry.make();
    const catalogAtom = Atom.make<EnvironmentCatalogState>({
      isReady: true,
      entries: new Map([
        [
          home,
          {
            target: new PrimaryConnectionTarget({
              environmentId: home,
              label: "Home",
              httpBaseUrl: "https://home.test",
              wsBaseUrl: "wss://home.test",
            }),
            enabled: true,
            profile: Option.none(),
          },
        ],
      ]),
    });
    const row = (machine: number, n: number, change: number) => {
      const running = machine * PER_MACHINE + n < RUNNING * PER_MACHINE && n === 0;
      const at = DateTime.makeUnsafe(BASE_MS + change * 1000);
      return makeRawThreadShell({
        id: ThreadId.make("m" + machine + "-t" + n),
        projectId: ProjectId.make("m" + machine + "-p"),
        title: "Machine " + machine + " thread " + n,
        // One change in four is a status change; the others are streaming ticks.
        status: running ? (change % 4 === 3 ? "waiting" : "running") : "idle",
        latestVisibleMessage: running
          ? { id: ("msg-" + change) as never, role: "assistant", text: "streamed " + change, updatedAt: at }
          : null,
        updatedAt: at,
      });
    };
    const rows = new Map<string, ReturnType<typeof makeRawThreadShell>>();
    for (let machine = 0; machine < MACHINE_COUNT; machine += 1)
      for (let n = 0; n < PER_MACHINE; n += 1) rows.set("m" + machine + "-t" + n, row(machine, n, 0));
    let sequence = 1;
    const snapshotOf = (): OrchestrationV2ShellSnapshot => ({
      schemaVersion: 1,
      snapshotSequence: sequence,
      projects: [],
      archivedThreads: [],
      threads: [...rows.values()],
    });
    const live = Atom.make<OrchestrationV2ShellSnapshot | null>(snapshotOf());
    const steady = createScopedSteadyShellAtoms({
      catalogValueAtom: catalogAtom,
      liveEnvironmentIdsAtom: Atom.make<ReadonlyArray<EnvironmentId>>([home]),
      snapshotAtom: () => live,
      cachedSnapshotAtom: () => Atom.make<OrchestrationV2ShellSnapshot | null>(null),
      shellStateAtom: () => Atom.make<EnvironmentShellState>({ ...EMPTY_SHELL_STATE, status: "live", generation: 1 }),
      rowActionsAtom: () => Atom.make(0),
      connectionStateAtom: () =>
        Atom.make<AsyncResult.AsyncResult<SupervisorConnectionState, never>>(AsyncResult.success(AVAILABLE_CONNECTION_STATE)),
    });
    const navigation = createEnvironmentThreadShellAtoms({
      catalogValueAtom: catalogAtom,
      snapshotAtom: steady.snapshotAtom,
    }).navigationThreadShellsAtom;
    let notifications = 0;
    const stop = registry.subscribe(navigation, () => {
      notifications += 1;
      registry.get(navigation);
    });
    expect(registry.get(navigation)).toHaveLength(MACHINE_COUNT * PER_MACHINE);
    notifications = 0;

    // Each running thread's card changes once a second; the host sends what changed in each 300 ms window at once.
    const changes = new Map<number, Array<number>>();
    for (let machine = 0; machine < RUNNING; machine += 1)
      for (let second = 0; second < DURATION_S; second += 1) {
        const at = second * 1000 + ((machine * 137) % 1000);
        const window = Math.ceil((at + 1) / WINDOW_MS);
        changes.set(window, [...(changes.get(window) ?? []), machine]);
      }
    let sets = 0;
    let renders = 0;
    let rebuildMs = 0;
    let shown: unknown = registry.get(navigation);
    const changeCount = new Map<number, number>();
    for (const window of [...changes.keys()].sort((a, b) => a - b)) {
      for (const machine of changes.get(window) ?? []) {
        const change = (changeCount.get(machine) ?? 0) + 1;
        changeCount.set(machine, change);
        rows.set("m" + machine + "-t0", row(machine, 0, change));
      }
      sequence += 1;
      const started = performance.now();
      registry.set(live, snapshotOf());
      const value = registry.get(navigation);
      rebuildMs += performance.now() - started;
      sets += 1;
      if (value !== shown) renders += 1;
      shown = value;
    }
    stop();
    registry.dispose();
    console.log(
      "PERF fleet GOAT 2 home",
      JSON.stringify({
        threads: MACHINE_COUNT * PER_MACHINE,
        running: RUNNING,
        snapshotSetsPerSecond: sets / DURATION_S,
        notificationsPerSecond: notifications / DURATION_S,
        homeRendersPerSecond: renders / DURATION_S,
        listRebuildMsPerSet: Number((rebuildMs / sets).toFixed(3)),
      }),
    );
    expect(notifications).toBeLessThanOrEqual(sets);
    expect(renders).toBeLessThanOrEqual(sets);
  });
});
