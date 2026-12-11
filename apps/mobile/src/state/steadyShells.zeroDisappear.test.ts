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
  type OrchestrationV2ThreadShell,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { afterEach, describe, expect, it } from "vite-plus/test";

import { createScopedSteadyShellAtoms } from "./steadyShells";

// Zero-Disappear: a Home row leaves only when its host deletes or archives the thread.
const MACHINES = 5;
const NOW = DateTime.makeUnsafe("2026-12-01T12:00:00.000Z");
const machine = (index: number) => EnvironmentId.make(`machine-${index}`);

function row(machineIndex: number, name: string, archived = false): OrchestrationV2ThreadShell {
  const id = ThreadId.make(`${name}-on-${machineIndex}`);
  return {
    id,
    projectId: ProjectId.make(`project-${machineIndex}`),
    title: `${name} on machine ${machineIndex}`,
    providerInstanceId: ProviderInstanceId.make("codex"),
    modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.4" },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    activeProviderThreadId: null,
    lineage: { rootThreadId: id, parentThreadId: null, relationshipToParent: null },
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
    archivedAt: archived ? NOW : null,
    settledOverride: null,
    settledAt: null,
    lastVisitedAt: null,
    deletedAt: null,
  };
}

function shell(
  seq: number,
  threads: ReadonlyArray<OrchestrationV2ThreadShell>,
): OrchestrationV2ShellSnapshot {
  return { schemaVersion: 1, snapshotSequence: seq, projects: [], threads, archivedThreads: [] };
}

function harness() {
  const registry = AtomRegistry.make();
  const catalog: EnvironmentCatalogState = {
    isReady: true,
    entries: new Map(
      Array.from({ length: MACHINES }, (_, index) => {
        const environmentId = machine(index);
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
    ),
  };
  const catalogAtom = Atom.make(catalog);
  const liveIds = Atom.make<ReadonlyArray<EnvironmentId>>([machine(0), machine(1), machine(2)]);
  const live = new Map<EnvironmentId, Atom.Writable<OrchestrationV2ShellSnapshot | null>>();
  const cached = new Map<EnvironmentId, Atom.Writable<OrchestrationV2ShellSnapshot | null>>();
  const states = new Map<EnvironmentId, Atom.Writable<EnvironmentShellState>>();
  const rowActions = Atom.make(0);
  const connection = Atom.make<AsyncResult.AsyncResult<SupervisorConnectionState, never>>(
    AsyncResult.success(AVAILABLE_CONNECTION_STATE),
  );
  for (let index = 0; index < MACHINES; index += 1) {
    const id = machine(index);
    const rows = shell(1, [row(index, "alpha"), row(index, "beta")]);
    const isLive = index < 3;
    live.set(id, Atom.make<OrchestrationV2ShellSnapshot | null>(isLive ? rows : null));
    cached.set(id, Atom.make<OrchestrationV2ShellSnapshot | null>(rows));
    states.set(
      id,
      Atom.make<EnvironmentShellState>(
        isLive
          ? { ...EMPTY_SHELL_STATE, snapshot: Option.some(rows), status: "live", generation: 1 }
          : EMPTY_SHELL_STATE,
      ),
    );
  }
  const steady = createScopedSteadyShellAtoms({
    catalogValueAtom: catalogAtom,
    liveEnvironmentIdsAtom: liveIds,
    snapshotAtom: (id) => live.get(id)!,
    cachedSnapshotAtom: (id) => cached.get(id)!,
    shellStateAtom: (id) => states.get(id)!,
    rowActionsAtom: () => rowActions,
    connectionStateAtom: () => connection,
    // No release window: each step shows its result at once.
  });
  const homeRows = createEnvironmentThreadShellAtoms({
    catalogValueAtom: catalogAtom,
    snapshotAtom: steady.snapshotAtom,
  }).navigationThreadShellsAtom;
  const stop = registry.subscribe(homeRows, () => {});
  /** The titles a person sees on Home for one machine. */
  const visible = (index: number) =>
    registry
      .get(homeRows)
      .filter((thread) => thread.environmentId === machine(index))
      .map((thread) => thread.title);
  const setLive = (index: number, snapshot: OrchestrationV2ShellSnapshot | null) =>
    registry.set(live.get(machine(index))!, snapshot);
  const setState = (index: number, state: EnvironmentShellState) =>
    registry.set(states.get(machine(index))!, state);
  return {
    registry,
    liveIds,
    visible,
    setLive,
    setState,
    dispose: () => {
      stop();
      registry.dispose();
    },
  };
}

const BOTH = (index: number) => [`alpha on machine ${index}`, `beta on machine ${index}`];

describe("Home rows never disappear without a host tombstone", () => {
  let h: ReturnType<typeof harness>;
  afterEach(() => h.dispose());

  it("keeps a machine's rows when it goes offline", () => {
    h = harness();
    expect(h.visible(0)).toEqual(BOTH(0));
    const rows = shell(1, [row(0, "alpha"), row(0, "beta")]);
    // The connection drops: the shell keeps its snapshot and reports it as cached.
    h.setState(0, { ...EMPTY_SHELL_STATE, snapshot: Option.some(rows), status: "cached", generation: 1 });
    expect(h.visible(0)).toEqual(BOTH(0));
  });

  it("keeps a sleeping machine's rows when it becomes live before its live shell read anything", () => {
    h = harness();
    expect(h.visible(4)).toEqual(BOTH(4));
    // Opening machine 4 moves it into the live window; its new live shell has no rows yet.
    h.registry.set(h.liveIds, [machine(4), machine(0), machine(1)]);
    expect(h.visible(4)).toEqual(BOTH(4));
    // Machine 2 left the live window and keeps the rows it showed.
    expect(h.visible(2)).toEqual(BOTH(2));
  });

  it("keeps rows when the cache read failed and the machine then went offline", () => {
    h = harness();
    expect(h.visible(1)).toEqual(BOTH(1));
    // The live shell restarts, its cache read fails (no snapshot) and the socket is down.
    h.setLive(1, null);
    h.setState(1, { ...EMPTY_SHELL_STATE, status: "synchronizing" });
    h.setState(1, EMPTY_SHELL_STATE);
    expect(h.visible(1)).toEqual(BOTH(1));
    // It then leaves the live window: still the same rows.
    h.registry.set(h.liveIds, [machine(0), machine(2), machine(3)]);
    expect(h.visible(1)).toEqual(BOTH(1));
  });

  it("keeps a live machine's rows when it hands off to sleeping", () => {
    h = harness();
    h.registry.set(h.liveIds, [machine(3), machine(4), machine(1)]);
    expect(h.visible(0)).toEqual(BOTH(0));
    expect(h.visible(2)).toEqual(BOTH(2));
  });

  it("still removes a row the host deleted or archived", () => {
    h = harness();
    const removed = shell(2, [row(0, "alpha")]);
    h.setLive(0, removed);
    h.setState(0, { ...EMPTY_SHELL_STATE, snapshot: Option.some(removed), status: "live", generation: 2 });
    expect(h.visible(0)).toEqual(["alpha on machine 0"]);
    const archived = shell(3, [row(0, "alpha", true)]);
    h.setLive(0, archived);
    h.setState(0, { ...EMPTY_SHELL_STATE, snapshot: Option.some(archived), status: "live", generation: 2 });
    expect(h.visible(0)).toEqual([]);
  });
});

