import {
  AVAILABLE_CONNECTION_STATE,
  PrimaryConnectionTarget,
  type SupervisorConnectionState,
} from "@goat2/client-runtime/connection";
import type { EnvironmentCatalogState } from "@goat2/client-runtime/state/connections";
import { EMPTY_SHELL_STATE, type EnvironmentShellState } from "@goat2/client-runtime/state/shell";
import { createEnvironmentThreadShellAtoms } from "@goat2/client-runtime/state/threads";
import {
  EnvironmentId,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
  type OrchestrationV2ShellSnapshot,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import {
  defaultHotShellKvStore,
  resetHotShellStoreForTests,
} from "../persistence/hot-shell-store";
import {
  createScopedSteadyShellAtoms,
  FLEET_PREFERENCES_KEY,
  focusedMachineIdAtom,
  hydrateFleetPreferences,
  MAX_LIVE_MACHINES,
  pinnedMachineIdsAtom,
  recentMachineIdsAtom,
  recordMachineFocus,
  registerMachineFocusHandler,
  selectLiveEnvironmentIds,
  setFocusedMachine,
  togglePinnedMachine,
} from "./steadyShells";

function makeEnvironmentId(index: number): EnvironmentId {
  return EnvironmentId.make(`machine-${index}`);
}

function makeCatalog(count: number): EnvironmentCatalogState {
  const entries = new Map(
    Array.from({ length: count }, (_, index) => {
      const environmentId = makeEnvironmentId(index);
      return [
        environmentId,
        {
          target: new PrimaryConnectionTarget({
            environmentId,
            label: `Host ${index}`,
            httpBaseUrl: `https://host-${index}.example.test`,
            wsBaseUrl: `wss://host-${index}.example.test`,
          }),
          enabled: true,
          profile: Option.none(),
        },
      ] as const;
    }),
  );
  return { isReady: true, entries };
}

const NOW = DateTime.makeUnsafe("2026-11-01T12:00:00.000Z");

function makeSnapshot(seq: number, machineIndex?: number): OrchestrationV2ShellSnapshot {
  const projectId = ProjectId.make(`project-${machineIndex ?? 0}`);
  const threadId = ThreadId.make(`thread-${machineIndex ?? 0}-${seq}`);
  return {
    schemaVersion: 1,
    snapshotSequence: seq,
    projects: [],
    threads:
      machineIndex === undefined
        ? []
        : [
            {
              id: threadId,
              projectId,
              title: `Thread on machine ${machineIndex}`,
              providerInstanceId: ProviderInstanceId.make("codex"),
              modelSelection: {
                instanceId: ProviderInstanceId.make("codex"),
                model: "gpt-5.4",
              },
              runtimeMode: "full-access",
              interactionMode: "default",
              branch: null,
              worktreePath: null,
              activeProviderThreadId: null,
              lineage: {
                rootThreadId: threadId,
                parentThreadId: null,
                relationshipToParent: null,
              },
              forkedFrom: null,
              createdBy: "user",
              creationSource: "mobile",
              latestRunId: null,
              activeRunId: null,
              status: "idle",
              pendingRuntimeRequest: null,
              latestVisibleMessage: null,
              latestUserMessageAt: NOW,
              hasActionableProposedPlan: false,
              itemCount: 1,
              visibleItemCount: 1,
              createdAt: NOW,
              updatedAt: NOW,
              archivedAt: null,
              settledOverride: null,
              settledAt: null,
              lastVisitedAt: null,
              deletedAt: null,
            },
          ],
    archivedThreads: [],
  };
}

describe("scoped steadyShells (MAX_LIVE_MACHINES = 3)", () => {
  beforeEach(() => {
    resetHotShellStoreForTests();
  });
  it("caps live environments to 3 (1 focused + <= 2 pinned/recent) across a 30-machine fleet", () => {
    const enabledIds = Array.from({ length: 30 }, (_, index) => makeEnvironmentId(index));
    const selected = selectLiveEnvironmentIds({
      enabledIds,
      focusedId: makeEnvironmentId(14),
      pinnedIds: [makeEnvironmentId(2), makeEnvironmentId(27), makeEnvironmentId(9)],
      recentIds: [makeEnvironmentId(1), makeEnvironmentId(3)],
    });

    expect(MAX_LIVE_MACHINES).toBe(3);
    expect(selected).toEqual([makeEnvironmentId(14), makeEnvironmentId(2), makeEnvironmentId(27)]);
  });

  it("ignores churn on 27 sleeping machines without triggering steady-shell re-evaluations", () => {
    const registry = AtomRegistry.make();
    const catalogAtom = Atom.make(makeCatalog(30));
    const focusedAndPinned = Atom.make<ReadonlyArray<EnvironmentId>>([
      makeEnvironmentId(0),
      makeEnvironmentId(1),
      makeEnvironmentId(2),
    ]);

    const snapshotAtoms = new Map<
      EnvironmentId,
      Atom.Writable<OrchestrationV2ShellSnapshot | null>
    >();
    const shellStateAtoms = new Map<EnvironmentId, Atom.Writable<EnvironmentShellState>>();
    const rowActionAtoms = new Map<EnvironmentId, Atom.Writable<number>>();
    const connStateAtoms = new Map<
      EnvironmentId,
      Atom.Writable<AsyncResult.AsyncResult<SupervisorConnectionState, never>>
    >();

    for (let index = 0; index < 30; index += 1) {
      const id = makeEnvironmentId(index);
      snapshotAtoms.set(id, Atom.make<OrchestrationV2ShellSnapshot | null>(makeSnapshot(1)));
      shellStateAtoms.set(
        id,
        Atom.make<EnvironmentShellState>({ ...EMPTY_SHELL_STATE, status: "live", generation: 1 }),
      );
      rowActionAtoms.set(id, Atom.make(0));
      connStateAtoms.set(
        id,
        Atom.make<AsyncResult.AsyncResult<SupervisorConnectionState, never>>(
          AsyncResult.success(AVAILABLE_CONNECTION_STATE),
        ),
      );
    }

    const steady = createScopedSteadyShellAtoms({
      catalogValueAtom: catalogAtom,
      liveEnvironmentIdsAtom: focusedAndPinned,
      snapshotAtom: (id) => snapshotAtoms.get(id)!,
      shellStateAtom: (id) => shellStateAtoms.get(id)!,
      rowActionsAtom: (id) => rowActionAtoms.get(id)!,
      connectionStateAtom: (id) => connStateAtoms.get(id)!,
    });

    let evaluations = 0;
    const stop = registry.subscribe(steady.snapshotAtom(makeEnvironmentId(0)), () => {
      evaluations += 1;
    });

    try {
      expect(registry.get(steady.liveIdsAtom)).toHaveLength(3);
      expect(registry.get(steady.liveCatalogValueAtom).entries.size).toBe(3);

      // Mutate all 27 sleeping machines repeatedly.
      for (let index = 3; index < 30; index += 1) {
        const id = makeEnvironmentId(index);
        registry.set(snapshotAtoms.get(id)!, makeSnapshot(99));
        registry.set(shellStateAtoms.get(id)!, {
          ...EMPTY_SHELL_STATE,
          status: "synchronizing",
          generation: 5,
        });
      }
      registry.get(steady.snapshotAtom(makeEnvironmentId(0)));
      expect(evaluations).toBe(0);

      // Mutating focused machine #0 DOES propagate immediately.
      const updated = makeSnapshot(42);
      registry.set(snapshotAtoms.get(makeEnvironmentId(0))!, updated);
      expect(registry.get(steady.snapshotAtom(makeEnvironmentId(0)))).toBe(updated);
      expect(evaluations).toBe(1);
    } finally {
      stop();
      registry.dispose();
    }
  });

  it("keeps cached threads from all 30 enabled environments visible without waking live streams or invalidating sleeping peers on live ticks", () => {
    const registry = AtomRegistry.make();
    const catalogAtom = Atom.make(makeCatalog(30));
    const focusedAndPinned = Atom.make<ReadonlyArray<EnvironmentId>>([
      makeEnvironmentId(0),
      makeEnvironmentId(1),
      makeEnvironmentId(2),
    ]);

    const liveSnapshotReads = new Map<EnvironmentId, number>();
    const liveSnapshotSourceAtoms = new Map<
      EnvironmentId,
      Atom.Writable<OrchestrationV2ShellSnapshot | null>
    >();
    const liveSnapshotAtoms = new Map<
      EnvironmentId,
      Atom.Atom<OrchestrationV2ShellSnapshot | null>
    >();
    const cachedSnapshotAtoms = new Map<
      EnvironmentId,
      Atom.Writable<OrchestrationV2ShellSnapshot | null>
    >();
    const shellStateAtoms = new Map<EnvironmentId, Atom.Writable<EnvironmentShellState>>();
    const rowActionAtoms = new Map<EnvironmentId, Atom.Writable<number>>();
    const connStateAtoms = new Map<
      EnvironmentId,
      Atom.Writable<AsyncResult.AsyncResult<SupervisorConnectionState, never>>
    >();

    for (let index = 0; index < 30; index += 1) {
      const id = makeEnvironmentId(index);
      const source = Atom.make<OrchestrationV2ShellSnapshot | null>(makeSnapshot(1, index));
      liveSnapshotSourceAtoms.set(id, source);
      liveSnapshotAtoms.set(
        id,
        Atom.make((get) => {
          liveSnapshotReads.set(id, (liveSnapshotReads.get(id) ?? 0) + 1);
          return get(source);
        }),
      );
      cachedSnapshotAtoms.set(id, Atom.make<OrchestrationV2ShellSnapshot | null>(makeSnapshot(1, index)));
      shellStateAtoms.set(
        id,
        Atom.make<EnvironmentShellState>({
          ...EMPTY_SHELL_STATE,
          status: index < 3 ? "live" : "cached",
          generation: 1,
        }),
      );
      rowActionAtoms.set(id, Atom.make(0));
      connStateAtoms.set(
        id,
        Atom.make<AsyncResult.AsyncResult<SupervisorConnectionState, never>>(
          AsyncResult.success(AVAILABLE_CONNECTION_STATE),
        ),
      );
    }

    const steady = createScopedSteadyShellAtoms({
      catalogValueAtom: catalogAtom,
      liveEnvironmentIdsAtom: focusedAndPinned,
      snapshotAtom: (id) => liveSnapshotAtoms.get(id)!,
      cachedSnapshotAtom: (id) => cachedSnapshotAtoms.get(id)!,
      shellStateAtom: (id) => shellStateAtoms.get(id)!,
      rowActionsAtom: (id) => rowActionAtoms.get(id)!,
      connectionStateAtom: (id) => connStateAtoms.get(id)!,
    });

    const navigationShellsAtom = createEnvironmentThreadShellAtoms({
      catalogValueAtom: catalogAtom,
      snapshotAtom: steady.snapshotAtom,
    }).navigationThreadShellsAtom;

    let sleepingNotifications = 0;
    const stopSleeping = registry.subscribe(steady.snapshotAtom(makeEnvironmentId(17)), () => {
      sleepingNotifications += 1;
    });
    let peer1Notifications = 0;
    const stopPeer1 = registry.subscribe(steady.snapshotAtom(makeEnvironmentId(1)), () => {
      peer1Notifications += 1;
    });

    try {
      expect(registry.get(steady.liveMachineIdsAtom)).toHaveLength(3);
      const visibleThreads = registry.get(navigationShellsAtom);
      expect(visibleThreads).toHaveLength(30);
      expect(
        visibleThreads.some((thread) => thread.environmentId === makeEnvironmentId(17)),
      ).toBe(true);
      expect(
        visibleThreads.some((thread) => thread.environmentId === makeEnvironmentId(29)),
      ).toBe(true);

      // Sleeping peers 3..29 must NEVER wake live `input.snapshotAtom`.
      for (let index = 3; index < 30; index += 1) {
        expect(liveSnapshotReads.get(makeEnvironmentId(index)) ?? 0).toBe(0);
      }

      // Tick live machine #0 repeatedly: sleeping peer #17 and unchanged live peer #1 must NOT invalidate.
      const beforeSleepNotifs = sleepingNotifications;
      const beforePeer1Notifs = peer1Notifications;
      registry.set(liveSnapshotSourceAtoms.get(makeEnvironmentId(0))!, makeSnapshot(2, 0));
      registry.set(liveSnapshotSourceAtoms.get(makeEnvironmentId(0))!, makeSnapshot(3, 0));
      expect(sleepingNotifications).toBe(beforeSleepNotifs);
      expect(peer1Notifications).toBe(beforePeer1Notifs);
      for (let index = 3; index < 30; index += 1) {
        expect(liveSnapshotReads.get(makeEnvironmentId(index)) ?? 0).toBe(0);
      }

      // Rotating live machine #0 out of the live window retains its freshest in-session snapshot
      // (seq 3, not the older cold-boot cached seq 1) without keeping its live stream active.
      registry.set(focusedAndPinned, [
        makeEnvironmentId(17),
        makeEnvironmentId(1),
        makeEnvironmentId(2),
      ]);
      expect(registry.get(steady.snapshotAtom(makeEnvironmentId(0)))?.snapshotSequence).toBe(3);

      // A live machine whose snapshot resets to null (its shell restarted and read nothing yet)
      // keeps the rows it showed: only a host tombstone removes a row.
      registry.set(liveSnapshotSourceAtoms.get(makeEnvironmentId(1))!, null);
      registry.set(shellStateAtoms.get(makeEnvironmentId(1))!, {
        ...EMPTY_SHELL_STATE,
        status: "live",
        generation: 2,
      });
      expect(registry.get(steady.snapshotAtom(makeEnvironmentId(1)))?.threads).toHaveLength(1);
      registry.set(focusedAndPinned, [
        makeEnvironmentId(17),
        makeEnvironmentId(2),
        makeEnvironmentId(5),
      ]);
      expect(registry.get(steady.snapshotAtom(makeEnvironmentId(1)))?.threads).toHaveLength(1);
    } finally {
      stopSleeping();
      stopPeer1();
      registry.dispose();
    }
  });

  it("persists and hydrates focusedMachineId, pinnedMachineIds, and recentMachineIds and notifies focus handler", () => {
    const registry = AtomRegistry.make();
    const onFocus = vi.fn();
    const unregister = registerMachineFocusHandler(onFocus);

    try {
      hydrateFleetPreferences(registry);
      expect(registry.get(focusedMachineIdAtom)).toBeNull();
      expect(registry.get(pinnedMachineIdsAtom)).toEqual([]);
      expect(registry.get(recentMachineIdsAtom)).toEqual([]);

      const m1 = makeEnvironmentId(1);
      const m2 = makeEnvironmentId(2);
      const m3 = makeEnvironmentId(3);

      setFocusedMachine(registry, m1);
      recordMachineFocus(registry, m2);
      togglePinnedMachine(registry, m3);
      togglePinnedMachine(registry, m1);

      expect(registry.get(focusedMachineIdAtom)).toBe(m2);
      expect(registry.get(pinnedMachineIdsAtom)).toEqual([m1, m3]);
      expect(registry.get(recentMachineIdsAtom)).toEqual([m2, m1]);
      expect(onFocus).toHaveBeenNthCalledWith(1, m1);
      expect(onFocus).toHaveBeenNthCalledWith(2, m2);

      // Persisted synchronously in defaultHotShellKvStore.
      const raw = defaultHotShellKvStore.getStringSync(FLEET_PREFERENCES_KEY);
      expect(raw).not.toBeNull();

      // Rehydrating into a brand new AtomRegistry restores the exact persisted state.
      const restartedRegistry = AtomRegistry.make();
      try {
        hydrateFleetPreferences(restartedRegistry);
        expect(restartedRegistry.get(focusedMachineIdAtom)).toBe(m2);
        expect(restartedRegistry.get(pinnedMachineIdsAtom)).toEqual([m1, m3]);
        expect(restartedRegistry.get(recentMachineIdsAtom)).toEqual([m2, m1]);

        // Unpinning and clearing focus persists cleanly.
        togglePinnedMachine(restartedRegistry, m1);
        setFocusedMachine(restartedRegistry, null);
        expect(restartedRegistry.get(pinnedMachineIdsAtom)).toEqual([m3]);
        expect(restartedRegistry.get(focusedMachineIdAtom)).toBeNull();
        expect(onFocus).toHaveBeenLastCalledWith(null);
      } finally {
        restartedRegistry.dispose();
      }
    } finally {
      unregister();
      registry.dispose();
    }
  });

  it("caps live steady-shell atoms strictly at MAX_LIVE_MACHINES (3) across 100 connected machines while preserving machine #100 visibility", () => {
    const registry = AtomRegistry.make();
    const envIds = Array.from({ length: 100 }, (_, i) => makeEnvironmentId(i));
    const catalogAtom = Atom.make<EnvironmentCatalogState>(makeCatalog(100));
    const selectedLive = Atom.make<ReadonlyArray<EnvironmentId>>(
      selectLiveEnvironmentIds({
        enabledIds: envIds,
        focusedId: envIds[0]!,
        pinnedIds: [envIds[1]!, envIds[2]!, envIds[50]!, envIds[94]!],
        recentIds: [envIds[99]!],
      }),
    );
    const liveSnapshotReads = new Map<EnvironmentId, number>();
    const liveSnapshotSources = new Map(
      envIds.map((id, i) => [id, Atom.make<OrchestrationV2ShellSnapshot | null>(makeSnapshot(1, i))] as const),
    );
    const cachedSnapshotSources = new Map(
      envIds.map((id, i) => [id, Atom.make<OrchestrationV2ShellSnapshot | null>(makeSnapshot(1, i))] as const),
    );
    const shellStateSources = new Map(
      envIds.map((id, i) => [
        id,
        Atom.make<EnvironmentShellState>({
          ...EMPTY_SHELL_STATE,
          status: i < MAX_LIVE_MACHINES ? "live" : "cached",
          generation: 1,
        }),
      ] as const),
    );
    const rowActionSources = new Map(envIds.map((id) => [id, Atom.make(0)] as const));
    const connSources = new Map(
      envIds.map((id) => [
        id,
        Atom.make<AsyncResult.AsyncResult<SupervisorConnectionState, never>>(
          AsyncResult.success(AVAILABLE_CONNECTION_STATE),
        ),
      ] as const),
    );

    const steady = createScopedSteadyShellAtoms({
      catalogValueAtom: catalogAtom,
      liveEnvironmentIdsAtom: selectedLive,
      snapshotAtom: (id) =>
        Atom.make((get) => {
          liveSnapshotReads.set(id, (liveSnapshotReads.get(id) ?? 0) + 1);
          return get(liveSnapshotSources.get(id)!);
        }),
      cachedSnapshotAtom: (id) => cachedSnapshotSources.get(id)!,
      shellStateAtom: (id) => shellStateSources.get(id)!,
      rowActionsAtom: (id) => rowActionSources.get(id)!,
      connectionStateAtom: (id) => connSources.get(id)!,
    });
    const navAtom = createEnvironmentThreadShellAtoms({
      catalogValueAtom: catalogAtom,
      snapshotAtom: steady.snapshotAtom,
    }).navigationThreadShellsAtom;

    const stopLive = registry.mount(steady.liveMachineIdsAtom);
    const stopNav = registry.mount(navAtom);
    try {
      expect(registry.get(steady.liveMachineIdsAtom)).toEqual([envIds[0], envIds[1], envIds[2]]);
      const threads = registry.get(navAtom);
      expect(threads).toHaveLength(100);
      expect(threads.some((t) => t.environmentId === envIds[94])).toBe(true);
      expect(threads.some((t) => t.environmentId === envIds[99])).toBe(true);
      // Sleeping machines #4..#100 never wake live snapshot atoms.
      for (let i = 3; i < 100; i += 1) {
        expect(liveSnapshotReads.get(envIds[i]!) ?? 0).toBe(0);
      }
    } finally {
      stopNav();
      stopLive();
      registry.dispose();
    }
  });
});
