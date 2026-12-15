// @vitest-environment jsdom
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import { RegistryContext } from "@effect/atom-react";
import { applyFleetSummaryFrame, createFleetSummaryState } from "@goat2/client";
import { FleetInterestSession } from "@goat2/client/fleet-interest";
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
import { act, createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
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
  hotShellSnapshotAtom: null as unknown as Atom.Writable<
    import("../../persistence/hot-shell-store").HotShellSnapshot | null,
    import("../../persistence/hot-shell-store").HotShellSnapshot | null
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
}));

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
    let atom = mocks.threadIndexByEnv.get(key);
    if (!atom) {
      atom = EffectAtom.make<ReadonlyMap<ThreadId, OrchestrationV2ThreadShell>>(new Map());
      mocks.threadIndexByEnv.set(key, atom);
    }
    return atom;
  };
  return {
    decisionInbox: { summaryAtom: mocks.summaryAtom },
    hotShellSnapshotAtom: mocks.hotShellSnapshotAtom,
    steadyLiveMachineIdsAtom: mocks.liveMachineIdsAtom,
    environmentThreadShells: {
      environmentThreadIndexAtom: mocks.environmentThreadIndexAtom,
    },
  };
});

vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: mocks.workspaceEnvironments }),
}));

import { NativeWorkspaceTabActivityContext } from "../../native/v5-workspace-context";
import {
  HOT_SHELL_SCHEMA_VERSION,
  createMemoryKvBackend,
  resetHotShellStoreForTests,
} from "../../persistence/hot-shell-store";
import { clearDisplayData, installDisplayStore } from "../../persistence/pairedDisplayCache";
import {
  attachForegroundResumeAppState,
  foregroundResumeCoordinator,
  resetForegroundResumeCoordinatorForTests,
} from "../../state/foreground-resume-coordinator";
import { MAX_LIVE_MACHINES } from "../../state/steadyShells";
import type { FleetMachineSummary } from "./fleetModel";
import {
  createBoundedFleetThreadShellsAtom,
  useFleetMachines,
} from "./useFleetMachines";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function makeWireThreadShell(input: {
  readonly id: string;
  readonly status: "idle" | "running" | "waiting";
  readonly updatedAt?: string;
  readonly itemCount?: number;
  readonly remoteMachine?: { readonly nodeId: string; readonly name: string };
}): OrchestrationV2ThreadShell {
  const now = DateTime.makeUnsafe(input.updatedAt ?? "2026-12-15T05:00:00.000Z");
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
    itemCount: input.itemCount ?? 1,
    visibleItemCount: input.itemCount ?? 1,
    latestVisibleMessage: null,
    hasActionableProposedPlan: false,
    pendingRuntimeRequest: null,
    lineage: {
      parentThreadId: null,
      relationshipToParent: null,
      rootThreadId: null,
    },
    createdBy: "user",
    creationSource: "mobile",
    ...(input.remoteMachine ? { remoteMachine: input.remoteMachine } : {}),
  } as unknown as OrchestrationV2ThreadShell;
}

function makeEightOfTenFleet(seq: number, options?: {
  readonly liveHeadHash?: string;
  readonly runningOnPeer1?: number;
}) {
  const runningOnPeer1 = options?.runningOnPeer1 ?? 1;
  const hash = options?.liveHeadHash ?? `h-${seq}`;
  return [
    {
      machine: { nodeId: "hub", name: "Hub Mac" },
      state: "online" as const,
      running: 1,
      waiting: 0,
      counters: {
        storeEpoch: "e-hub",
        counterSeq: seq,
        running: 1,
        attention: 0,
        completed: 10,
        completedUnread: 0,
        failed: 0,
        total: 11,
      },
    },
    ...Array.from({ length: 9 }, (_, index) => {
      const online = index < 7;
      const running = index === 0 ? runningOnPeer1 : 0;
      return {
        machine: { nodeId: `peer-${index + 1}`, name: `Peer ${index + 1}` },
        state: online ? ("online" as const) : ("offline" as const),
        running,
        waiting: 0,
        counters: {
          storeEpoch: `e-p${index + 1}`,
          counterSeq: index === 0 ? seq : 1,
          running,
          attention: 0,
          completed: 5,
          completedUnread: 0,
          failed: 0,
          total: 5 + running,
        },
        ...(online
          ? {
              liveHeads: {
                storeEpoch: 1,
                digestSeq: seq,
                overflow: 0,
                contentHash: `${hash}-${index}`,
                heads: [
                  {
                    threadId: `thr-${index}`,
                    titleShort: `Task ${hash}`,
                    status: "running" as const,
                    providerInstanceId: "prov-1",
                    activityBucket30s: 100 + seq,
                  },
                ],
              },
            }
          : {}),
      };
    }),
  ];
}

describe("useFleetMachines render-storm & churn regressions", () => {
  beforeEach(() => {
    mocks.threadIndexByEnv.clear();
    mocks.workspaceEnvironments = [];
    resetHotShellStoreForTests();
    resetForegroundResumeCoordinatorForTests();
  });

  it("renders once (not 2x via usePeerLabels setHeld) per counter delta across 8/10 online machines and preserves offline peer fallback + revocation", async () => {
    const stopDisplay = installDisplayStore({
      kv: createMemoryKvBackend(),
      scopes: async () => ["pair-1"],
      now: Date.now,
      seal: async (value) => value,
      open: async (value) => value,
    });
    const registry = AtomRegistry.make();
    const hubId = EnvironmentId.make("hub-env");
    mocks.workspaceEnvironments = [
      { environmentId: hubId, environmentLabel: "Hub Mac", connectionState: "connected", isEnabled: true },
    ];
    let renders = 0;
    let latest: ReadonlyArray<FleetMachineSummary> = [];
    function Probe() {
      renders += 1;
      latest = useFleetMachines();
      return null;
    }
    const summaryState = createFleetSummaryState();
    const fleet = new FleetInterestSession(String(hubId), "hub", {
      openMachine: () => {},
      setMachineInterest: () => {},
    });
    const root = createRoot(document.createElement("div"));
    try {
      await act(async () => {
        root.render(createElement(RegistryContext.Provider, { value: registry }, createElement(Probe)));
      });
      await act(async () => {
        fleet.update(
          applyFleetSummaryFrame(summaryState, {
            type: "fleet_summary",
            machines: makeEightOfTenFleet(1, { runningOnPeer1: 1 }),
          })!.machines,
        );
      });
      expect(latest).toHaveLength(10);
      expect(latest.filter((m) => m.status === "online")).toHaveLength(8);
      renders = 0;

      // 15 counter-changing deltas with unchanged peer membership {nodeId, name, off}:
      // must render at most 1x per delta (never 2x from usePeerLabels calling setHeld with a fresh object).
      for (let step = 2; step <= 16; step += 1) {
        await act(async () => {
          fleet.update(
            applyFleetSummaryFrame(summaryState, {
              type: "fleet_delta",
              updated: [makeEightOfTenFleet(step, { runningOnPeer1: (step % 3) + 1 })[1]!],
            })!.machines,
          );
        });
      }
      expect(renders).toBe(15);
      expect(latest.find((m) => m.label === "Peer 1")?.runningCount).toBe((16 % 3) + 1);

      // Disconnect still keeps saved peer labels offline, and clearDisplayData revokes immediately.
      await act(async () => {
        fleet.close();
      });
      expect(latest).toHaveLength(10);
      expect(latest.find((m) => m.label === "Peer 1")?.status).toBe("offline");
      await act(async () => {
        clearDisplayData(hubId);
      });
      expect(latest).toHaveLength(1);
    } finally {
      await act(async () => {
        fleet.close();
        root.unmount();
      });
      stopDisplay();
    }
  });

  it("causes 0 re-renders on liveHeads-only fleet_delta churn while keeping 8/10 counts accurate", async () => {
    const registry = AtomRegistry.make();
    const hubId = EnvironmentId.make("hub-liveheads");
    mocks.workspaceEnvironments = [
      { environmentId: hubId, environmentLabel: "Hub Mac", connectionState: "connected", isEnabled: true },
    ];
    let renders = 0;
    let latest: ReadonlyArray<FleetMachineSummary> = [];
    function Probe() {
      renders += 1;
      latest = useFleetMachines();
      return null;
    }
    const summaryState = createFleetSummaryState();
    const fleet = new FleetInterestSession(String(hubId), "hub", {
      openMachine: () => {},
      setMachineInterest: () => {},
    });
    const root = createRoot(document.createElement("div"));
    try {
      await act(async () => {
        root.render(createElement(RegistryContext.Provider, { value: registry }, createElement(Probe)));
      });
      await act(async () => {
        fleet.update(
          applyFleetSummaryFrame(summaryState, {
            type: "fleet_summary",
            machines: makeEightOfTenFleet(1, { liveHeadHash: "initial" }),
          })!.machines,
        );
      });
      expect(latest.filter((m) => m.status === "online")).toHaveLength(8);
      renders = 0;

      // 20 liveHeads-only updates (same status, enabled, hidden, work counters; only liveHeads.contentHash changes).
      for (let i = 1; i <= 20; i += 1) {
        const updatedPeer = makeEightOfTenFleet(1, { liveHeadHash: `tick-${i}` })[1]!;
        await act(async () => {
          fleet.update(
            applyFleetSummaryFrame(summaryState, {
              type: "fleet_delta",
              updated: [updatedPeer],
            })!.machines,
          );
        });
      }
      expect(renders).toBe(0);
    } finally {
      await act(async () => {
        fleet.close();
        root.unmount();
      });
    }
  });

  it("returns the exact same FleetMachineSummary[] reference across unrelated parent re-renders", () => {
    const registry = AtomRegistry.make();
    const hubId = EnvironmentId.make("hub-stable");
    mocks.workspaceEnvironments = [
      { environmentId: hubId, environmentLabel: "Hub Mac", connectionState: "connected", isEnabled: true },
    ];
    const returnedRefs: Array<ReadonlyArray<FleetMachineSummary>> = [];
    let bumpParent!: () => void;
    function Probe() {
      const [tick, setTick] = useState(0);
      bumpParent = () => setTick((n) => n + 1);
      const machines = useFleetMachines();
      returnedRefs.push(machines);
      return createElement("div", null, tick);
    }
    const summaryState = createFleetSummaryState();
    const fleet = new FleetInterestSession(String(hubId), "hub", {
      openMachine: () => {},
      setMachineInterest: () => {},
    });
    const root = createRoot(document.createElement("div"));
    try {
      act(() => {
        fleet.update(
          applyFleetSummaryFrame(summaryState, {
            type: "fleet_summary",
            machines: makeEightOfTenFleet(1),
          })!.machines,
        );
        root.render(createElement(RegistryContext.Provider, { value: registry }, createElement(Probe)));
      });
      const settled = returnedRefs.at(-1)!;
      returnedRefs.length = 0;
      for (let i = 0; i < 6; i += 1) {
        act(() => bumpParent());
      }
      expect(returnedRefs).toHaveLength(6);
      for (const ref of returnedRefs) {
        expect(ref).toBe(settled);
      }
    } finally {
      act(() => {
        fleet.close();
        root.unmount();
      });
    }
  });

  it("causes 0 re-renders on non-machine hotShellSnapshotAtom updates (cards, drafts, cursors, savedAt)", () => {
    const registry = AtomRegistry.make();
    const hubId = EnvironmentId.make("hub-hotshell");
    mocks.workspaceEnvironments = [
      { environmentId: hubId, environmentLabel: "Hub Mac", connectionState: "connected", isEnabled: true },
    ];
    const baseSnapshot = {
      schemaVersion: HOT_SHELL_SCHEMA_VERSION,
      savedAt: 1000,
      lastRoute: "Bots",
      activeMachineId: String(hubId),
      machines: [
        {
          id: "peer-nonlive",
          name: "Peer Nonlive",
          status: "sleeping" as const,
          route: "via-home" as const,
          waiting: 1,
          running: 2,
          unread: 0,
          lastActivityMs: 100,
          summarySeq: 1,
        },
      ],
      cards: [],
      pinnedBots: [],
      inboxCounts: { needsYou: 1, unread: 0, pendingApprovals: 0 },
      cursors: {},
      composerDrafts: {},
      outboxCount: 0,
    };
    registry.set(mocks.hotShellSnapshotAtom, baseSnapshot);
    let renders = 0;
    function Probe() {
      renders += 1;
      useFleetMachines();
      return null;
    }
    const root = createRoot(document.createElement("div"));
    try {
      act(() => {
        root.render(createElement(RegistryContext.Provider, { value: registry }, createElement(Probe)));
      });
      renders = 0;

      for (let i = 1; i <= 10; i += 1) {
        act(() => {
          registry.set(mocks.hotShellSnapshotAtom, {
            ...baseSnapshot,
            savedAt: 1000 + i * 5000,
            composerDrafts: { draft: `typing ${i}` },
            outboxCount: i,
            cursors: { [String(hubId)]: String(i) },
          });
        });
      }
      expect(renders).toBe(0);
    } finally {
      act(() => root.unmount());
    }
  });

  it("pauses fleet churn re-renders in hidden retained iOS tabs and refreshes synchronously when shown", () => {
    const registry = AtomRegistry.make();
    const hubId = EnvironmentId.make("hub-hidden-tab");
    mocks.workspaceEnvironments = [
      { environmentId: hubId, environmentLabel: "Hub Mac", connectionState: "connected", isEnabled: true },
    ];
    let renders = 0;
    let latest: ReadonlyArray<FleetMachineSummary> = [];
    function Probe() {
      renders += 1;
      latest = useFleetMachines();
      return null;
    }
    const summaryState = createFleetSummaryState();
    const fleet = new FleetInterestSession(String(hubId), "hub", {
      openMachine: () => {},
      setMachineInterest: () => {},
    });
    const root = createRoot(document.createElement("div"));
    const renderWithActive = (active: boolean) =>
      root.render(
        createElement(
          RegistryContext.Provider,
          { value: registry },
          createElement(
            NativeWorkspaceTabActivityContext.Provider,
            { value: { active, isActive: () => active } },
            createElement(Probe),
          ),
        ),
      );
    try {
      act(() => {
        fleet.update(
          applyFleetSummaryFrame(summaryState, {
            type: "fleet_summary",
            machines: makeEightOfTenFleet(1, { runningOnPeer1: 1 }),
          })!.machines,
        );
        renderWithActive(false);
      });
      expect(latest.find((m) => m.label === "Peer 1")?.runningCount).toBe(1);
      renders = 0;

      // Hidden tab receives 10 fleet counter deltas -> 0 renders while inactive.
      for (let step = 2; step <= 11; step += 1) {
        act(() => {
          fleet.update(
            applyFleetSummaryFrame(summaryState, {
              type: "fleet_delta",
              updated: [makeEightOfTenFleet(step, { runningOnPeer1: 4 })[1]!],
            })!.machines,
          );
        });
      }
      expect(renders).toBe(0);

      // Tab becomes active again -> immediately sees updated count 4.
      act(() => {
        renderWithActive(true);
      });
      expect(latest.find((m) => m.label === "Peer 1")?.runningCount).toBe(4);
    } finally {
      act(() => {
        fleet.close();
        root.unmount();
      });
    }
  });

  it("createBoundedFleetThreadShellsAtom ignores idle local thread churn and working-bot streaming ticks", () => {
    const registry = AtomRegistry.make();
    const hubId = EnvironmentId.make("hub-bounded");
    const liveIdsAtom = Atom.make<ReadonlyArray<EnvironmentId>>([hubId]);
    const working = makeWireThreadShell({ id: "bot-main", status: "running", itemCount: 1 });
    const remoteIdle = makeWireThreadShell({
      id: "goat2-remote:peer-9:t-idle",
      status: "idle",
      remoteMachine: { nodeId: "peer-9", name: "Peer 9" },
    });
    const idleThreads = Array.from({ length: 50 }, (_, i) =>
      makeWireThreadShell({ id: `idle-${i}`, status: "idle" }),
    );
    const indexAtom = Atom.make<ReadonlyMap<ThreadId, OrchestrationV2ThreadShell>>(
      new Map([[working.id, working], [remoteIdle.id, remoteIdle], ...idleThreads.map((t) => [t.id, t] as const)]),
    );
    const boundedAtom = createBoundedFleetThreadShellsAtom({
      liveMachineIdsAtom: liveIdsAtom,
      environmentThreadIndexAtom: () => indexAtom,
      maxLiveMachines: MAX_LIVE_MACHINES,
    });

    const initial = registry.get(boundedAtom);
    // Retains working thread + remoteMachine representative, not 50 plain idle local threads.
    expect(initial.threads.length).toBeLessThanOrEqual(2);

    // Working bot streams updatedAt + itemCount, and idle local threads are added/removed/reordered:
    // bounded state reference MUST stay identical.
    for (let tick = 2; tick <= 15; tick += 1) {
      const streamingBot = makeWireThreadShell({
        id: "bot-main",
        status: "running",
        updatedAt: `2026-12-15T05:00:${String(tick).padStart(2, "0")}.000Z`,
        itemCount: tick,
      });
      const extraIdle = makeWireThreadShell({ id: `idle-extra-${tick}`, status: "idle" });
      const nextMap = new Map<ThreadId, OrchestrationV2ThreadShell>([
        [extraIdle.id, extraIdle],
        [remoteIdle.id, remoteIdle],
        [streamingBot.id, streamingBot],
        ...idleThreads.slice(tick % 10).map((t) => [t.id, t] as const),
      ]);
      registry.set(indexAtom, nextMap);
      expect(registry.get(boundedAtom)).toBe(initial);
    }
  });

  it("React Compiler caches useFleetMachines summary derivation under Metro iOS release flags", () => {
    const mobileRoot = NodePath.resolve(__dirname, "../../..");
    const requireFromMobile = NodeModule.createRequire(NodePath.join(mobileRoot, "package.json"));
    const babel: {
      transformFileSync: (file: string, options: Record<string, unknown>) => { readonly ast?: unknown } | null;
    } = requireFromMobile("@babel/core");
    const babelConfig = requireFromMobile("./babel.config.js")({ cache: () => {} });
    const events: Array<{ readonly kind: string }> = [];
    const presets = babelConfig.presets.map(([name, options]: [string, object]) =>
      name === "babel-preset-expo"
        ? [
            requireFromMobile.resolve(name),
            {
              ...options,
              "react-compiler": {
                logger: { logEvent: (_: string, event: { readonly kind: string }) => events.push(event) },
              },
            },
          ]
        : [name, options],
    );
    const result = babel.transformFileSync(
      NodePath.join(mobileRoot, "src/features/fleet/useFleetMachines.ts"),
      {
        babelrc: false,
        configFile: false,
        cwd: mobileRoot,
        presets,
        caller: {
          name: "metro",
          bundler: "metro",
          platform: "ios",
          isDev: false,
          isServer: false,
          isNodeModule: false,
          supportsStaticESM: true,
          supportsReactCompiler: true,
        },
        code: false,
        ast: true,
      },
    );
    expect(events.filter((e) => e.kind === "CompileError" || e.kind === "CompileSkip")).toEqual([]);
    const cached: boolean[] = [];
    const walk = (value: unknown, ancestors: ReadonlyArray<Record<string, unknown>>) => {
      if (typeof value !== "object" || value === null) return;
      const node = "type" in value && typeof (value as { type?: unknown }).type === "string"
        ? (value as Record<string, unknown>)
        : null;
      if (
        node?.type === "CallExpression" &&
        typeof node.callee === "object" &&
        node.callee !== null &&
        (node.callee as { type?: string; name?: string }).type === "Identifier" &&
        (node.callee as { name?: string }).name === "deriveFleetMachineSummaries"
      ) {
        cached.push(
          ancestors.some(
            (ancestor, index) =>
              ancestor.type === "IfStatement" &&
              ancestors[index + 1] === ancestor.consequent &&
              JSON.stringify(ancestor.test).includes('"name":"$"'),
          ),
        );
      }
      const nextAncestors = node ? [...ancestors, node] : ancestors;
      for (const child of Object.values(value)) walk(child, nextAncestors);
    };
    walk(result?.ast, []);
    expect(cached).toEqual([true]);
  });

  it("never resurfaces revoked peers after clearDisplayData while a tab is hidden or background-paused", async () => {
    const stopDisplay = installDisplayStore({
      kv: createMemoryKvBackend(),
      scopes: async () => ["pair-revoke"],
      now: Date.now,
      seal: async (value) => value,
      open: async (value) => value,
    });
    const registry = AtomRegistry.make();
    const hubId = EnvironmentId.make("hub-hidden-revoke");
    mocks.workspaceEnvironments = [
      { environmentId: hubId, environmentLabel: "Hub Mac", connectionState: "connected", isEnabled: true },
    ];
    let renders = 0;
    let latest: ReadonlyArray<FleetMachineSummary> = [];
    function Probe() {
      renders += 1;
      latest = useFleetMachines();
      return null;
    }
    const summaryState = createFleetSummaryState();
    const fleet = new FleetInterestSession(String(hubId), "hub", {
      openMachine: () => {},
      setMachineInterest: () => {},
    });
    const root = createRoot(document.createElement("div"));
    const renderTab = (active: boolean) =>
      root.render(
        createElement(
          RegistryContext.Provider,
          { value: registry },
          createElement(
            NativeWorkspaceTabActivityContext.Provider,
            { value: { active, isActive: () => active } },
            createElement(Probe),
          ),
        ),
      );
    try {
      // Mount active with 10 machines -> usePeerLabels records membership under S1.
      await act(async () => {
        fleet.update(
          applyFleetSummaryFrame(summaryState, {
            type: "fleet_summary",
            machines: makeEightOfTenFleet(1),
          })!.machines,
        );
        renderTab(true);
      });
      expect(latest).toHaveLength(10);

      // Hide tab, then disconnect + revoke display cache while hidden.
      await act(async () => {
        renderTab(false);
      });
      renders = 0;
      await act(async () => {
        fleet.close();
        clearDisplayData(hubId);
      });
      expect(renders).toBe(0);

      // Reveal tab -> revoked peers MUST stay gone (only paired hub row remains).
      await act(async () => {
        renderTab(true);
      });
      expect(latest.map((m) => m.label)).toEqual(["Hub Mac"]);
    } finally {
      await act(async () => {
        fleet.close();
        root.unmount();
      });
      stopDisplay();
    }
  });

  it("stays frozen on visible false->true while background-paused and never resurfaces revoked peers after resume", async () => {
    const stopDisplay = installDisplayStore({
      kv: createMemoryKvBackend(),
      scopes: async () => ["pair-bg"],
      now: Date.now,
      seal: async (value) => value,
      open: async (value) => value,
    });
    let appStateListener: ((next: string) => void) | null = null;
    let currentAppState = "active";
    attachForegroundResumeAppState(
      {
        get currentState() {
          return currentAppState;
        },
        addEventListener: (_type, listener) => {
          appStateListener = listener as (next: string) => void;
          return {
            remove: () => {
              appStateListener = null;
            },
          };
        },
      },
      "ios",
    );
    const registry = AtomRegistry.make();
    const hubId = EnvironmentId.make("hub-bg-pause");
    mocks.workspaceEnvironments = [
      { environmentId: hubId, environmentLabel: "Hub Mac", connectionState: "connected", isEnabled: true },
    ];
    let latest: ReadonlyArray<FleetMachineSummary> = [];
    function Probe() {
      latest = useFleetMachines();
      return null;
    }
    const summaryState = createFleetSummaryState();
    const fleet = new FleetInterestSession(String(hubId), "hub", {
      openMachine: () => {},
      setMachineInterest: () => {},
    });
    const root = createRoot(document.createElement("div"));
    const renderTab = (active: boolean) =>
      root.render(
        createElement(
          RegistryContext.Provider,
          { value: registry },
          createElement(
            NativeWorkspaceTabActivityContext.Provider,
            { value: { active, isActive: () => active } },
            createElement(Probe),
          ),
        ),
      );
    try {
      await act(async () => {
        fleet.update(
          applyFleetSummaryFrame(summaryState, {
            type: "fleet_summary",
            machines: makeEightOfTenFleet(1, { runningOnPeer1: 1 }),
          })!.machines,
        );
        renderTab(false);
      });
      expect(latest.find((m) => m.label === "Peer 1")?.runningCount).toBe(1);

      // Background the app so background-render pause is active.
      await act(async () => {
        currentAppState = "background";
        appStateListener?.("background");
      });
      expect(foregroundResumeCoordinator.isBackgroundRenderPaused()).toBe(true);

      // Live fleet updates while backgrounded, then tab visibility flips false -> true during pause:
      // held snapshot must stay frozen (runningCount=1) until afterPaint unfreezes it.
      await act(async () => {
        fleet.update(
          applyFleetSummaryFrame(summaryState, {
            type: "fleet_delta",
            updated: [makeEightOfTenFleet(2, { runningOnPeer1: 4 })[1]!],
          })!.machines,
        );
        renderTab(true);
      });
      expect(latest.find((m) => m.label === "Peer 1")?.runningCount).toBe(1);

      // Disconnect + revoke while still background-paused, then resume to active -> afterPaint reveals clean state.
      vi.useFakeTimers();
      try {
        await act(async () => {
          fleet.close();
          clearDisplayData(hubId);
          currentAppState = "active";
          appStateListener?.("active");
        });
        await act(async () => {
          await vi.advanceTimersByTimeAsync(200);
        });
      } finally {
        vi.useRealTimers();
      }
      expect(latest.map((m) => m.label)).toEqual(["Hub Mac"]);
    } finally {
      await act(async () => {
        fleet.close();
        root.unmount();
      });
      resetForegroundResumeCoordinatorForTests();
      stopDisplay();
    }
  });

  it("hidden consumer re-rendering with stale frozen snapshots does not prune active session counters", () => {
    const registry = AtomRegistry.make();
    const hubId = EnvironmentId.make("hub-no-prune");
    const envInput = [
      { environmentId: hubId, label: "Hub Mac", connectionState: "connected", isEnabled: true },
    ];
    mocks.workspaceEnvironments = [
      { environmentId: hubId, environmentLabel: "Hub Mac", connectionState: "connected", isEnabled: true },
    ];
    let hiddenBump!: () => void;
    let activeLatest: ReadonlyArray<FleetMachineSummary> = [];
    function HiddenProbe() {
      const [tick, setTick] = useState(0);
      hiddenBump = () => setTick((n) => n + 1);
      // Inline array option forces deriveFleetMachineSummaries to re-run while hidden.
      useFleetMachines({ environments: [...envInput] });
      return createElement("div", null, tick);
    }
    function ActiveProbe() {
      activeLatest = useFleetMachines();
      return null;
    }
    const summaryState = createFleetSummaryState();
    const fleet = new FleetInterestSession(String(hubId), "hub", {
      openMachine: () => {},
      setMachineInterest: () => {},
    });
    const root = createRoot(document.createElement("div"));
    try {
      // Mount hidden probe BEFORE fleet connects (so its frozen snapshot is []), and active probe alongside it.
      act(() => {
        root.render(
          createElement(
            RegistryContext.Provider,
            { value: registry },
            createElement(
              NativeWorkspaceTabActivityContext.Provider,
              { value: { active: false, isActive: () => false } },
              createElement(HiddenProbe),
            ),
            createElement(
              NativeWorkspaceTabActivityContext.Provider,
              { value: { active: true, isActive: () => true } },
              createElement(ActiveProbe),
            ),
          ),
        );
      });
      // Active probe sees Peer 1 move from epoch e1 -> e2 (retiring e1 in sessionFleetHostCounters).
      const peerAt = (storeEpoch: string, counterSeq: number, running: number) => ({
        machine: { nodeId: "peer-1", name: "Peer 1" },
        state: "online" as const,
        running,
        waiting: 0,
        counters: {
          storeEpoch,
          counterSeq,
          running,
          attention: 0,
          completed: 0,
          completedUnread: 0,
          failed: 0,
          total: running,
        },
      });
      act(() => {
        fleet.update(
          applyFleetSummaryFrame(summaryState, {
            type: "fleet_summary",
            machines: [{ machine: { nodeId: "hub", name: "Hub Mac" }, state: "online" }, peerAt("e1", 5, 3)],
          })!.machines,
        );
      });
      act(() => {
        fleet.update(
          applyFleetSummaryFrame(summaryState, {
            type: "fleet_delta",
            updated: [peerAt("e2", 1, 0)],
          })!.machines,
        );
      });
      expect(activeLatest.find((m) => m.label === "Peer 1")?.runningCount).toBe(0);

      // Re-render hidden probe with its stale [] snapshot -> MUST NOT wipe retired epoch e1!
      act(() => hiddenBump());

      // A stale late frame from retired epoch e1 arrives while the hub is still listed (e.g. a new
      // socket before the old closes): sessionFleetHostCounters MUST still remember e1 is retired and reject it.
      const reconnected = new FleetInterestSession(String(hubId), "hub", {
        openMachine: () => {},
        setMachineInterest: () => {},
      });
      try {
        act(() => {
          reconnected.update([
            { status: { machine: { nodeId: "hub", name: "Hub Mac" }, state: "online" } },
            {
              status: { machine: { nodeId: "peer-1", name: "Peer 1" }, state: "online" },
              work: {
                running: 3,
                attention: 0,
                agents: [],
                counters: {
                  storeEpoch: "e1",
                  counterSeq: 6,
                  running: 3,
                  attention: 0,
                  completed: 0,
                  completedUnread: 0,
                  failed: 0,
                  total: 3,
                },
              },
            },
          ]);
        });
        expect(activeLatest.find((m) => m.label === "Peer 1")?.runningCount).toBe(0);
      } finally {
        act(() => reconnected.close());
      }
    } finally {
      act(() => {
        fleet.close();
        root.unmount();
      });
    }
  });
});
