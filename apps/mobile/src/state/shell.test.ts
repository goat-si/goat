import { retireResumeCache } from "../connection/resumeCacheRetirement";
import {
  AVAILABLE_CONNECTION_STATE,
  PrimaryConnectionTarget,
  type SupervisorConnectionState,
} from "@goat2/client-runtime/connection";
import type { EnvironmentCatalogState } from "@goat2/client-runtime/state/connections";
import { EMPTY_SHELL_STATE, type EnvironmentShellState } from "@goat2/client-runtime/state/shell";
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
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  focusMobileMachine: vi.fn(),
  setMobileHomeEnvironment: vi.fn(),
  setVisibleMobileMachines: vi.fn(),
  catalogAtom: null as Atom.Writable<EnvironmentCatalogState> | null,
  shellStateAtoms: new Map<EnvironmentId, Atom.Writable<EnvironmentShellState>>(),
  connStateAtoms: new Map<
    EnvironmentId,
    Atom.Writable<AsyncResult.AsyncResult<SupervisorConnectionState, never>>
  >(),
  touchedShellEnvIds: new Set<EnvironmentId>(),
  touchedConnEnvIds: new Set<EnvironmentId>(),
}));

vi.mock("../connection/runtime", () => ({
  connectionAtomRuntime: {},
  focusMobileMachine: mocks.focusMobileMachine,
  setMobileHomeEnvironment: mocks.setMobileHomeEnvironment,
  setVisibleMobileMachines: mocks.setVisibleMobileMachines,
}));

vi.mock("@goat2/client-runtime/state/shell", async () => {
  const actual = await vi.importActual<typeof import("@goat2/client-runtime/state/shell")>(
    "@goat2/client-runtime/state/shell",
  );
  return {
    ...actual,
    createShellEnvironmentAtoms: () => ({}),
    createEnvironmentShellAtoms: () => ({
      stateAtom: () => Atom.make(AsyncResult.success(actual.EMPTY_SHELL_STATE)),
      stateValueAtom: (environmentId: EnvironmentId) => {
        mocks.touchedShellEnvIds.add(environmentId);
        let atom = mocks.shellStateAtoms.get(environmentId);
        if (!atom) {
          atom = Atom.make<EnvironmentShellState>(actual.EMPTY_SHELL_STATE);
          mocks.shellStateAtoms.set(environmentId, atom);
        }
        return atom;
      },
    }),
    createEnvironmentSnapshotAtom: () => () => Atom.make(null),
  };
});

vi.mock("../connection/catalog", () => ({
  environmentCatalog: {
    get catalogValueAtom() {
      if (!mocks.catalogAtom) {
        mocks.catalogAtom = Atom.make<EnvironmentCatalogState>({
          isReady: true,
          entries: new Map(),
        });
      }
      return mocks.catalogAtom;
    },
    stateAtom: (environmentId: EnvironmentId) => {
      mocks.touchedConnEnvIds.add(environmentId);
      let atom = mocks.connStateAtoms.get(environmentId);
      if (!atom) {
        atom = Atom.make<AsyncResult.AsyncResult<SupervisorConnectionState, never>>(
          AsyncResult.success(AVAILABLE_CONNECTION_STATE),
        );
        mocks.connStateAtoms.set(environmentId, atom);
      }
      return atom;
    },
  },
}));

vi.mock("./use-composer-drafts", () => ({
  composerDraftsAtom: Atom.make<Record<string, { readonly text: string }>>({}),
  composerDraftsLoadedAtom: Atom.make(true),
}));

vi.mock("./thread-outbox", () => ({
  threadOutboxManager: {
    queuedMessagesByThreadKeyAtom: Atom.make<Record<string, ReadonlyArray<unknown>>>({}),
  },
}));

import { flushGoat2CursorPersistenceSync } from "../connection/cursor-persistence";

import {
  defaultHotShellKvStore,
  HOT_SHELL_MAX_BYTES,
  HOT_SHELL_SCHEMA_VERSION,
  readHotShellSnapshotSync,
  resetHotShellStoreForTests,
  writeHotShellSnapshotSync,
} from "../persistence/hot-shell-store";
import {
  environmentShell,
  environmentShellSummaryAtom,
  hotShellCursorForEnvironment,
  hotShellEnvironmentsAtom,
  hotShellSnapshotAtom,
  hotShellThreadShellsAtom,
  installHotShellPersistence,
  mapHotShellMachineToWorkspaceEnvironment,
  MAX_LIVE_MACHINES,
  persistHotShellSnapshot,
  refreshHotShellSnapshotAtom,
  seedShellCursorFromHotShell,
  setFocusedMachine,
} from "./shell";

const NOW = DateTime.makeUnsafe("2026-11-10T12:00:00.000Z");

function makeShellSnapshot(
  environmentId: EnvironmentId,
  seq: number,
  waiting: boolean,
): OrchestrationV2ShellSnapshot {
  const threadId = ThreadId.make(`thread-${environmentId}-${seq}`);
  return {
    schemaVersion: 1,
    snapshotSequence: seq,
    projects: [],
    threads: [
      {
        id: threadId,
        projectId: ProjectId.make("project-1"),
        title: `Task ${seq} on ${environmentId}`,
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
        latestVisibleMessage: {
          id: "msg-1" as never,
          role: "assistant",
          text: "Ready for review",
          updatedAt: NOW,
        },
        latestUserMessageAt: NOW,
        hasActionableProposedPlan: waiting,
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

describe("shell L1 hot-shell persistence and focus propagation", () => {
  beforeEach(() => {
    mocks.focusMobileMachine.mockReset();
    mocks.setMobileHomeEnvironment.mockReset();
    mocks.setVisibleMobileMachines.mockReset();
    mocks.shellStateAtoms.clear();
    mocks.connStateAtoms.clear();
    mocks.touchedShellEnvIds.clear();
    mocks.touchedConnEnvIds.clear();
    mocks.catalogAtom = Atom.make<EnvironmentCatalogState>({ isReady: true, entries: new Map() });
    resetHotShellStoreForTests();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it.each([true, false])("throttles changing triggers during running=%s and flushes on background", (running) => {
    vi.useFakeTimers();
    vi.setSystemTime(1_700_000_000_000);
    const registry = AtomRegistry.make();
    const env = EnvironmentId.make("cadence-machine");
    registry.set(mocks.catalogAtom!, { isReady: true, entries: new Map([[env, {
      target: new PrimaryConnectionTarget({ environmentId: env, label: "Host", httpBaseUrl: "https://a.example.test", wsBaseUrl: "wss://a.example.test" }),
      enabled: true, profile: Option.none(),
    }]]) });
    setFocusedMachine(registry, env);
    const shell = environmentShell.stateValueAtom(env) as Atom.Writable<EnvironmentShellState>;
    const snapshot = makeShellSnapshot(env, 1, false);
    const update = (n: number) => registry.set(shell, {
      ...EMPTY_SHELL_STATE, status: "live", snapshot: Option.some({ ...snapshot, threads: [{
        ...snapshot.threads[0]!, title: `Task ${n}`, status: running ? ("running" as const) : ("idle" as const),
      }] }),
    });
    update(0);
    const dispose = installHotShellPersistence(registry);
    try {
      let writes = 0;
      let savedAt = readHotShellSnapshotSync()?.savedAt;
      for (let n = 1; n <= 60; n++) {
        update(n);
        vi.advanceTimersByTime(1000);
        const next = readHotShellSnapshotSync()?.savedAt;
        if (next !== savedAt) { writes++; savedAt = next; }
      }
      expect(writes).toBe(running ? 5 : 13);
      update(61);
      flushGoat2CursorPersistenceSync();
      expect(readHotShellSnapshotSync()?.cards[0]?.title).toBe("Task 61");
    } finally { dispose(); registry.dispose(); }
  });

  it("writes compact L1 hot-shell snapshots via installHotShellPersistence and updates hotShellSnapshotAtom", async () => {
    vi.useFakeTimers();
    const registry = AtomRegistry.make();
    const envA = EnvironmentId.make("machine-a");
    const envB = EnvironmentId.make("machine-b");

    const catalogEntries = new Map([
      [
        envA,
        {
          target: new PrimaryConnectionTarget({
            environmentId: envA,
            label: "Mac Studio",
            httpBaseUrl: "https://a.example.test",
            wsBaseUrl: "wss://a.example.test",
          }),
          enabled: true,
          profile: Option.none(),
        },
      ],
      [
        envB,
        {
          target: new PrimaryConnectionTarget({
            environmentId: envB,
            label: "GPU Box",
            httpBaseUrl: "https://b.example.test",
            wsBaseUrl: "wss://b.example.test",
          }),
          enabled: true,
          profile: Option.none(),
        },
      ],
    ]);

    let nowMs = 1_700_000_000_000;
    const dispose = installHotShellPersistence(registry, {
      throttleMs: 500,
      now: () => nowMs,
    });

    try {
      registry.set(mocks.catalogAtom!, { isReady: true, entries: catalogEntries });
      setFocusedMachine(registry, envA);

      // Update shell for machine-a.
      const shellA = mocks.shellStateAtoms.get(envA)!;
      registry.set(shellA, {
        ...EMPTY_SHELL_STATE,
        status: "live",
        snapshot: Option.some(makeShellSnapshot(envA, 12, true)),
      });

      // Advance past throttle window to flush trailing write.
      nowMs += 600;
      vi.advanceTimersByTime(600);

      const persisted = readHotShellSnapshotSync();
      expect(persisted).not.toBeNull();
      expect(persisted?.activeMachineId).toBe(envA);
      expect(persisted?.machines).toHaveLength(2);
      expect(persisted?.cursors[envA]).toBe("12");
      expect(persisted?.inboxCounts.needsYou).toBe(1);
      expect(persisted?.cards[0]?.status).toBe("waiting");
      expect(registry.get(hotShellSnapshotAtom)).toEqual(persisted);

      // Direct persistHotShellSnapshot stays within 256 KiB budget.
      const directResult = persistHotShellSnapshot(registry, { now: () => nowMs });
      expect(directResult).not.toBeNull();
      expect(directResult!.bytes).toBeLessThanOrEqual(HOT_SHELL_MAX_BYTES);

      // refreshHotShellSnapshotAtom reflects synchronous L1 storage.
      expect(refreshHotShellSnapshotAtom(registry)).toEqual(directResult!.snapshot);
      const gate = Promise.withResolvers<void>();
      const clear = retireResumeCache(envA, () => gate.promise);
      const rewritten = persistHotShellSnapshot(registry, { now: () => nowMs });
      gate.resolve();
      await clear;
      expect(rewritten?.snapshot.cards.some((card) => card.environmentId === envA)).toBe(false);

      // Focusing machine propagates both machine ref and environmentId to focusMobileMachine without circular imports.
      expect(mocks.focusMobileMachine).toHaveBeenCalledWith(
        {
          nodeId: String(envA),
          name: String(envA),
        },
        envA,
      );
      expect(mocks.setMobileHomeEnvironment).toHaveBeenCalledWith(envA, null);
      expect(mocks.setVisibleMobileMachines).toHaveBeenLastCalledWith([
        { nodeId: String(envA), name: "Mac Studio" },
        { nodeId: String(envB), name: "GPU Box" },
      ]);
      const visibleCallCountBeforeRedundantTick = mocks.setVisibleMobileMachines.mock.calls.length;
      // Updating shell content without changing live machine set must not spam setVisibleMobileMachines.
      registry.set(shellA, {
        ...EMPTY_SHELL_STATE,
        status: "live",
        snapshot: Option.some(makeShellSnapshot(envA, 13, false)),
      });
      expect(mocks.setVisibleMobileMachines.mock.calls.length).toBe(
        visibleCallCountBeforeRedundantTick,
      );
    } finally {
      dispose();
      registry.dispose();
    }
  });

  // Fleet of 100 (owner 2026-12-05, docs/lanes/goat2_fleet_scale_100.md M2): the cold-start snapshot kept the first 30
  // machines by catalog order, so machines 31-100 with waiting or running threads were absent until live answers came.
  it("keeps machines with waiting or running threads in the cold-start snapshot of a 100-machine fleet", () => {
    const registry = AtomRegistry.make();
    const ids = Array.from({ length: 100 }, (_, n) => EnvironmentId.make("env-" + String(n).padStart(3, "0")));
    const catalogEntries = new Map(
      ids.map((id) => [
        id,
        {
          target: new PrimaryConnectionTarget({
            environmentId: id,
            label: "Worker " + id,
            httpBaseUrl: "https://" + id + ".example.test",
            wsBaseUrl: "wss://" + id + ".example.test",
          }),
          enabled: true,
          profile: Option.none(),
        },
      ]),
    );
    const busy = ids.slice(90);
    writeHotShellSnapshotSync({
      schemaVersion: HOT_SHELL_SCHEMA_VERSION,
      savedAt: 1_700_000_000_000,
      lastRoute: "Home",
      activeMachineId: null,
      machines: busy.map((id, n) => ({
        id: String(id),
        name: "Worker " + id,
        status: "online",
        route: "direct",
        waiting: n % 2,
        running: 1 - (n % 2),
        unread: 0,
        lastActivityMs: 1_700_000_000_000 + n,
        summarySeq: 1,
      })),
      cards: busy.map((id) => ({
        environmentId: String(id),
        threadId: "thread-" + id,
        projectId: "project-1",
        title: "Busy on " + id,
        status: "active",
        updatedAtMs: 1_700_000_000_000,
      })),
      pinnedBots: [],
      inboxCounts: { needsYou: 5, unread: 0, pendingApprovals: 0 },
      cursors: {},
      composerDrafts: {},
      outboxCount: 0,
    });
    try {
      registry.set(mocks.catalogAtom!, { isReady: true, entries: catalogEntries });
      const persisted = persistHotShellSnapshot(registry, { now: () => 1_700_000_001_000 })!.snapshot;
      const kept = new Set(persisted.machines.map((machine) => machine.id));
      expect(persisted.machines).toHaveLength(30);
      for (const id of busy) expect(kept.has(String(id))).toBe(true);
      expect(persisted.cards.map((card) => card.environmentId).sort()).toEqual(busy.map(String).sort());
    } finally {
      registry.dispose();
    }
  });

  it("hydrates Frame-0 summary, environments, thread shells, and cursors from hotShellSnapshotAtom before live shells arrive", () => {
    const registry = AtomRegistry.make();
    const envA = EnvironmentId.make("machine-a");
    const envB = EnvironmentId.make("machine-b");

    writeHotShellSnapshotSync({
      schemaVersion: HOT_SHELL_SCHEMA_VERSION,
      savedAt: 1_700_000_000_000,
      lastRoute: "Home",
      activeMachineId: String(envA),
      machines: [
        {
          id: String(envA),
          name: "Mac Studio",
          status: "online",
          route: "direct",
          waiting: 1,
          running: 0,
          unread: 1,
          lastActivityMs: 1_700_000_000_200,
          summarySeq: 42,
        },
        {
          id: String(envB),
          name: "Cloud Relay",
          status: "offline",
          route: "relayed",
          waiting: 0,
          running: 0,
          unread: 0,
          lastActivityMs: 1_700_000_000_100,
          summarySeq: 7,
        },
      ],
      cards: [
        {
          environmentId: String(envA),
          threadId: "thread-older",
          projectId: "project-1",
          title: "Older task",
          status: "idle",
          updatedAtMs: 1_700_000_000_100,
        },
        {
          environmentId: String(envA),
          threadId: "thread-newer",
          projectId: "project-1",
          title: "Newer waiting task",
          status: "waiting",
          updatedAtMs: 1_700_000_000_500,
          preview: "Needs approval",
        },
      ],
      pinnedBots: [],
      inboxCounts: { needsYou: 1, unread: 1, pendingApprovals: 0 },
      cursors: { [envA]: "42" },
      composerDrafts: {},
      outboxCount: 0,
    });
    defaultHotShellKvStore.setStringSync(
      `goat2:shell-cursor:${envB}`,
      JSON.stringify({ epoch: "epoch-b", cardSeq: 19 }),
    );

    try {
      // Simulate Frame 0: catalog not ready yet, no live shells populated.
      registry.set(mocks.catalogAtom!, { isReady: false, entries: new Map() });
      const refreshed = refreshHotShellSnapshotAtom(registry);
      expect(refreshed).not.toBeNull();

      registry.set(hotShellSnapshotAtom, { ...refreshed!, cards: [] });
      expect(registry.get(hotShellEnvironmentsAtom)).toHaveLength(2);
      expect(registry.get(environmentShellSummaryAtom).hasSnapshot).toBe(false);
      registry.set(hotShellSnapshotAtom, refreshed);

      // Summary reports hasSnapshot + hasCachedShell so Frame 0 skips empty skeletons.
      expect(registry.get(environmentShellSummaryAtom)).toMatchObject({
        hasSnapshot: true,
        hasCachedShell: true,
        hasLiveShell: false,
      });

      // Environments project cleanly from cached machines.
      const cachedEnvs = registry.get(hotShellEnvironmentsAtom);
      expect(cachedEnvs).toHaveLength(2);
      expect(cachedEnvs[0]).toEqual(
        mapHotShellMachineToWorkspaceEnvironment(refreshed!.machines[0]!),
      );
      expect(cachedEnvs[0]).toMatchObject({
        environmentId: envA,
        environmentLabel: "Mac Studio",
        isRelayManaged: false,
        connectionState: "connecting",
      });
      expect(cachedEnvs[1]).toMatchObject({
        environmentId: envB,
        environmentLabel: "Cloud Relay",
        isRelayManaged: true,
        connectionState: "offline",
      });

      // Thread shells synthesize valid rows sorted newest-first.
      const cachedThreads = registry.get(hotShellThreadShellsAtom);
      expect(cachedThreads.map((row) => row.id)).toEqual([
        ThreadId.make("thread-newer"),
        ThreadId.make("thread-older"),
      ]);
      expect(cachedThreads[0]?.hasActionableProposedPlan).toBe(false);
      expect(cachedThreads[0]?.source.latestVisibleMessage?.text).toBe("Needs approval");

      // Cursor seeding combines hot-shell snapshot cursors and persisted wire cursor KV.
      expect(hotShellCursorForEnvironment(envA, registry)).toBe("42");
      expect(seedShellCursorFromHotShell(envA, { registry })).toEqual({
        environmentId: envA,
        cursor: "42",
        persistedWireCursor: null,
      });
      expect(seedShellCursorFromHotShell(envB, { registry })).toEqual({
        environmentId: envB,
        cursor: "19",
        persistedWireCursor: { epoch: "epoch-b", cardSeq: 19 },
      });
    } finally {
      registry.dispose();
    }
  });

  it("preserves Frame-0 cached cards and non-live machine counts when the first persist fires before shell snapshots load", () => {
    const registry = AtomRegistry.make();
    const envA = EnvironmentId.make("env-cached-a");
    const envB = EnvironmentId.make("env-cached-b");
    const entryA = {
      target: new PrimaryConnectionTarget({
        environmentId: envA,
        label: "Mac Studio",
        httpBaseUrl: "https://a.example.test",
        wsBaseUrl: "wss://a.example.test",
      }),
      enabled: true,
      profile: Option.none(),
    };
    const entryB = {
      target: new PrimaryConnectionTarget({
        environmentId: envB,
        label: "Linux Rig",
        httpBaseUrl: "https://b.example.test",
        wsBaseUrl: "wss://b.example.test",
      }),
      enabled: true,
      profile: Option.none(),
    };

    writeHotShellSnapshotSync({
      schemaVersion: HOT_SHELL_SCHEMA_VERSION,
      savedAt: 1_700_000_000_000,
      lastRoute: "Home",
      activeMachineId: String(envA),
      machines: [
        {
          id: String(envA),
          name: "Mac Studio",
          status: "online",
          route: "direct",
          waiting: 2,
          running: 1,
          unread: 3,
          lastActivityMs: 1_700_000_000_500,
          summarySeq: 12,
        },
        {
          id: String(envB),
          name: "Linux Rig",
          status: "sleeping",
          route: "via-home",
          waiting: 1,
          running: 2,
          unread: 1,
          lastActivityMs: 1_700_000_000_300,
          summarySeq: 7,
        },
      ],
      cards: [
        {
          environmentId: String(envA),
          threadId: "thread-a1",
          projectId: "proj-a",
          title: "Deploy check",
          status: "waiting",
          updatedAtMs: 1_700_000_000_500,
        },
        {
          environmentId: String(envB),
          threadId: "thread-b1",
          projectId: "proj-b",
          title: "Nightly build",
          status: "active",
          updatedAtMs: 1_700_000_000_300,
        },
      ],
      pinnedBots: [],
      inboxCounts: { needsYou: 3, unread: 4, pendingApprovals: 2 },
      cursors: { [envA]: "12", [envB]: "7" },
      composerDrafts: {},
      outboxCount: 0,
    });
    refreshHotShellSnapshotAtom(registry);

    // Catalog becomes ready BEFORE any shell snapshot loads (both are Option.none()).
    const emptyShell: EnvironmentShellState = {
      ...EMPTY_SHELL_STATE,
      status: "synchronizing",
      snapshot: Option.none(),
      error: Option.none(),
    };
    registry.set(environmentShell.stateValueAtom(envA) as Atom.Writable<EnvironmentShellState>, emptyShell);
    registry.set(environmentShell.stateValueAtom(envB) as Atom.Writable<EnvironmentShellState>, emptyShell);
    registry.set(mocks.catalogAtom!, {
      isReady: true,
      entries: new Map([
        [envA, entryA],
        [envB, entryB],
      ]),
    });

    let nowMs = 1_700_000_010_000;
    const dispose = installHotShellPersistence(registry, {
      throttleMs: 500,
      now: () => nowMs,
    });

    try {
      // Trigger the immediate catalog-ready persist while no shell snapshots exist yet.
      registry.set(mocks.catalogAtom!, {
        isReady: true,
        entries: new Map([
          [envA, entryA],
          [envB, entryB],
        ]),
      });

      const persisted = readHotShellSnapshotSync();
      expect(persisted).not.toBeNull();
      expect(persisted?.cards.map((card) => card.threadId)).toEqual(["thread-a1", "thread-b1"]);
      expect(persisted?.machines.find((machine) => machine.id === String(envA))).toMatchObject({
        waiting: 2,
        running: 1,
        unread: 3,
      });
      expect(persisted?.machines.find((machine) => machine.id === String(envB))).toMatchObject({
        waiting: 1,
        running: 2,
        unread: 1,
      });
      expect(persisted?.inboxCounts).toEqual({
        needsYou: 3,
        unread: 4,
        pendingApprovals: 2,
      });
      expect(registry.get(hotShellThreadShellsAtom).map((row) => row.id)).toEqual([
        ThreadId.make("thread-a1"),
        ThreadId.make("thread-b1"),
      ]);
    } finally {
      dispose();
      registry.dispose();
    }
  });

  it("caps Frame-0 hot-shell persistence to <= MAX_LIVE_MACHINES shell/connection atoms across 30 machines while preserving non-live peers", () => {
    const registry = AtomRegistry.make();
    const envIds = Array.from({ length: 30 }, (_, index) => EnvironmentId.make(`machine-${index}`));
    const catalogEntries = new Map(
      envIds.map((envId, index) => [
        envId,
        {
          target: new PrimaryConnectionTarget({
            environmentId: envId,
            label: `Host ${index}`,
            httpBaseUrl: `https://host-${index}.example.test`,
            wsBaseUrl: `wss://host-${index}.example.test`,
          }),
          enabled: true,
          profile: Option.none(),
        },
      ]),
    );

    const peer25 = envIds[25]!;
    const peer26 = envIds[26]!;
    writeHotShellSnapshotSync({
      schemaVersion: HOT_SHELL_SCHEMA_VERSION,
      savedAt: 1_700_000_000_000,
      lastRoute: "Home",
      activeMachineId: String(envIds[0]!),
      machines: envIds.map((envId, index) => ({
        id: String(envId),
        name: `Host ${index}`,
        status: index === 25 ? "offline" : "sleeping",
        route: "direct",
        waiting: index === 25 ? 2 : 0,
        running: index === 25 ? 1 : 0,
        unread: index === 25 ? 3 : 0,
        lastActivityMs: index === 25 ? 1_700_000_000_900 : 1_700_000_000_100,
        summarySeq: index === 25 ? 77 : index,
      })),
      cards: [
        {
          environmentId: String(peer25),
          threadId: "thread-peer-25",
          projectId: "proj-25",
          title: "Cached non-live task",
          status: "waiting",
          updatedAtMs: 1_700_000_000_900,
          preview: "Preserved without mounting shell stream",
        },
      ],
      pinnedBots: [],
      inboxCounts: { needsYou: 2, unread: 3, pendingApprovals: 1 },
      cursors: { [peer25]: "77" },
      composerDrafts: {},
      outboxCount: 0,
    });
    defaultHotShellKvStore.setStringSync(
      `goat2:shell-cursor:${peer26}`,
      JSON.stringify({ epoch: "ep-26", cardSeq: 91 }),
    );
    refreshHotShellSnapshotAtom(registry);

    registry.set(mocks.catalogAtom!, { isReady: true, entries: catalogEntries });
    setFocusedMachine(registry, envIds[0]!);
    mocks.touchedShellEnvIds.clear();
    mocks.touchedConnEnvIds.clear();

    let nowMs = 1_700_000_020_000;
    const dispose = installHotShellPersistence(registry, {
      throttleMs: 500,
      now: () => nowMs,
    });

    try {
      const writeResult = persistHotShellSnapshot(registry, { now: () => nowMs });
      expect(writeResult).not.toBeNull();
      expect(mocks.touchedShellEnvIds.size).toBeLessThanOrEqual(MAX_LIVE_MACHINES);
      expect(mocks.touchedConnEnvIds.size).toBeLessThanOrEqual(MAX_LIVE_MACHINES);
      expect(mocks.touchedShellEnvIds.has(peer25)).toBe(false);
      expect(mocks.touchedConnEnvIds.has(peer25)).toBe(false);
      expect(mocks.touchedShellEnvIds.has(peer26)).toBe(false);
      expect(mocks.touchedConnEnvIds.has(peer26)).toBe(false);

      const persisted = readHotShellSnapshotSync();
      expect(persisted?.machines).toHaveLength(30);
      expect(persisted?.machines.find((machine) => machine.id === String(peer25))).toMatchObject({
        status: "offline",
        waiting: 2,
        running: 1,
        unread: 3,
        summarySeq: 77,
      });
      expect(persisted?.machines.find((machine) => machine.id === String(peer26))).toMatchObject({
        status: "sleeping",
        summarySeq: 91,
      });
      expect(persisted?.cursors[peer25]).toBe("77");
      expect(persisted?.cursors[peer26]).toBe("91");
      expect(persisted?.cards.map((card) => card.threadId)).toContain("thread-peer-25");
    } finally {
      dispose();
      registry.dispose();
    }
  });

  it("skips synchronous hot-shell SQLite writes during streaming-only updates on running threads and writes on completion", () => {
    vi.useFakeTimers();
    const registry = AtomRegistry.make();
    const envA = EnvironmentId.make("stream-machine");
    const catalogEntries = new Map([
      [
        envA,
        {
          target: new PrimaryConnectionTarget({
            environmentId: envA,
            label: "Mac Studio",
            httpBaseUrl: "https://a.example.test",
            wsBaseUrl: "wss://a.example.test",
          }),
          enabled: true,
          profile: Option.none(),
        },
      ],
    ]);

    let nowMs = 1_700_000_000_000;
    const dispose = installHotShellPersistence(registry, {
      throttleMs: 500,
      now: () => nowMs,
    });

    try {
      registry.set(mocks.catalogAtom!, { isReady: true, entries: catalogEntries });
      setFocusedMachine(registry, envA);

      const baseSnap = makeShellSnapshot(envA, 1, false);
      const runningThread = {
        ...baseSnap.threads[0]!,
        status: "running" as const,
        activeRunId: "run-1" as never,
      };
      const shellA = mocks.shellStateAtoms.get(envA)!;
      registry.set(shellA, {
        ...EMPTY_SHELL_STATE,
        status: "live",
        snapshot: Option.some({ ...baseSnap, snapshotSequence: 1, threads: [runningThread] }),
      });
      nowMs += 600;
      vi.advanceTimersByTime(600);
      const savedAfterStart = readHotShellSnapshotSync()?.savedAt;
      expect(savedAfterStart).toBeDefined();

      // Emit streaming-only updates (updatedAt, itemCount, visibleItemCount, latestVisibleMessage, seq).
      for (let seq = 2; seq <= 6; seq += 1) {
        nowMs += 600;
        const tickAt = DateTime.makeUnsafe(nowMs);
        registry.set(shellA, {
          ...EMPTY_SHELL_STATE,
          status: "live",
          snapshot: Option.some({
            ...baseSnap,
            snapshotSequence: seq,
            threads: [
              {
                ...runningThread,
                updatedAt: tickAt,
                itemCount: seq,
                visibleItemCount: seq,
                latestVisibleMessage: {
                  id: `msg-${seq}` as never,
                  role: "assistant" as const,
                  text: `Streaming token chunk ${seq}`,
                  updatedAt: tickAt,
                },
              },
            ],
          }),
        });
        vi.advanceTimersByTime(600);
      }

      // No synchronous SQLite rewrite should have fired during active streaming.
      expect(readHotShellSnapshotSync()?.savedAt).toBe(savedAfterStart);

      // Once the run completes (status -> idle, activeRunId -> null), persistence DOES flush.
      nowMs += 600;
      const doneAt = DateTime.makeUnsafe(nowMs);
      registry.set(shellA, {
        ...EMPTY_SHELL_STATE,
        status: "live",
        snapshot: Option.some({
          ...baseSnap,
          snapshotSequence: 7,
          threads: [
            {
              ...runningThread,
              status: "idle" as const,
              activeRunId: null,
              updatedAt: doneAt,
            },
          ],
        }),
      });
      vi.advanceTimersByTime(600);
      expect(readHotShellSnapshotSync()?.savedAt).toBeGreaterThan(savedAfterStart!);
      expect(readHotShellSnapshotSync()?.cursors[envA]).toBe("7");
    } finally {
      dispose();
      registry.dispose();
    }
  });

  it("does not mark waiting hot-shell cards as having an actionable proposed plan (U4)", () => {
    writeHotShellSnapshotSync({
      schemaVersion: HOT_SHELL_SCHEMA_VERSION,
      savedAt: 1_700_000_000_000,
      lastRoute: "Home",
      activeMachineId: "env-a",
      machines: [
        {
          id: "env-a",
          name: "Mac Studio",
          status: "online",
          route: "direct",
          waiting: 1,
          running: 0,
          unread: 0,
          lastActivityMs: 1_700_000_000_000,
          summarySeq: 1,
        },
      ],
      cards: [
        {
          environmentId: "env-a",
          threadId: "thread-waiting-1",
          projectId: "proj-1",
          title: "Needs approval",
          status: "waiting",
          updatedAtMs: 1_700_000_000_000,
        },
      ],
      pinnedBots: [],
      inboxCounts: { needsYou: 1, unread: 0, pendingApprovals: 1 },
      cursors: {},
      composerDrafts: {},
      outboxCount: 0,
    });
    const registry = AtomRegistry.make();
    try {
      refreshHotShellSnapshotAtom(registry);
      const shells = registry.get(hotShellThreadShellsAtom);
      expect(shells).toHaveLength(1);
      expect(shells[0]?.hasActionableProposedPlan).toBe(false);
    } finally {
      registry.dispose();
    }
  });
});
