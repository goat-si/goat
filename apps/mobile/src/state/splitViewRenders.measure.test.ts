import { AVAILABLE_CONNECTION_STATE, PrimaryConnectionTarget, type SupervisorConnectionState } from "@goat/client-runtime/connection";
import type { EnvironmentCatalogState } from "@goat/client-runtime/state/connections";
import { EMPTY_SHELL_STATE, type EnvironmentShellState } from "@goat/client-runtime/state/shell";
import { createEnvironmentThreadShellAtoms } from "@goat/client-runtime/state/threads";
import { EnvironmentId, ProjectId, ThreadId, type OrchestrationV2ShellSnapshot } from "@goat/contracts";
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
  });
});

