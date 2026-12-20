// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { ProjectCardPager } from "@goat2/client";
type ProjectCardRequest = Parameters<ConstructorParameters<typeof ProjectCardPager>[0]>[0];
type ProjectPageAnswer = Awaited<ReturnType<ConstructorParameters<typeof ProjectCardPager>[0]>>;
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import type { Preferences } from "../../persistence/mobile-preferences";
import { makeThreadShellFixture } from "../../test-fixtures";

const mocks = vi.hoisted(() => ({
  pagers: new Map<string, ProjectCardPager>(),
}));

vi.mock("@goat2/client-runtime/goat2/projectPages", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@goat2/client-runtime/goat2/projectPages")>();
  return {
    ...actual,
    projectCardPagerFor: (id: string) => {
      const pager = mocks.pagers.get(id);
      if (!pager) throw new Error(`Missing test pager for ${id}`);
      return pager;
    },
  };
});

vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentThreadShells: {
      quietThreadShellsAtom: Atom.make([]).pipe(Atom.keepAlive),
      goatBotObservationThreadKeysAtom: Atom.make(new Set<string>() as ReadonlySet<string>).pipe(
        Atom.keepAlive,
      ),
    },
    launchSubagentRowsAtom: Atom.make([]).pipe(Atom.keepAlive),
  };
});

vi.mock("../../state/preferences", async () => {
  const { AsyncResult, Atom } = await import("effect/reactivity");
  return {
    mobilePreferencesAtom: Atom.make(AsyncResult.success({})).pipe(Atom.keepAlive),
    updateMobilePreferencesAtom: Atom.make(null).pipe(Atom.keepAlive),
  };
});

vi.mock("../../state/olderSettledShelf", () => ({
  useOlderSettledShelf: () => ({ isListed: () => true, unloadedCount: () => 0 }),
  useOlderSettledShelfGrowth: () => {},
}));

vi.mock("./remoteLauncherReads", () => ({ useRemoteLauncherReads: () => {} }));

import { mobilePreferencesAtom } from "../../state/preferences";
import {
  createActiveRustShellStore,
  queryCardsInMemoryFallback,
  setActiveRustShellStore,
  summarizeCardsInMemoryFallback,
  type RustCardQueryCursor,
  type RustShellCardKey,
  type RustShellCardRecord,
  type RustShellKvEntry,
  type RustShellStoreNative,
} from "../../persistence/rustShellStore";
import { syncLiveShellThreadsToRustIndex } from "../../state/rustShellQueries";
import { resetThreadListV2LaunchGroupSession } from "./use-thread-list-v2-launch-groups";
import { usePagedThreadList } from "./usePagedThreadList";

const preferencesAtom = mobilePreferencesAtom as Atom.Writable<
  AsyncResult.AsyncResult<Preferences>
>;
const ENV_ID = EnvironmentId.make("env-1");
const NOW = "2026-12-18T12:00:00.000Z";

function makeShell(id: string, launchedBy?: string): EnvironmentThreadShell {
  const base = makeThreadShellFixture({
    environmentId: ENV_ID,
    id: ThreadId.make(id),
    title: id,
  });
  if (!launchedBy) return base;
  return {
    ...base,
    source: {
      ...base.source,
      launchedBy: {
        kind: "launch",
        threadId: ThreadId.make(launchedBy),
        environmentId: null,
        environmentLabel: null,
        threadTitle: null,
        via: "thread_launch",
      },
    },
  };
}

describe("OPT-19 / OPT-5 open P2: saved & route-expanded launch group 25-row initial cap and paging", () => {
  beforeEach(() => {
    mocks.pagers.clear();
    resetThreadListV2LaunchGroupSession();
  });

  it("caps saved-expanded launch groups at 25 loaded rows initially and auto-reads the first page when fewer than 25 are loaded", async () => {
    const requests: ProjectCardRequest[] = [];
    const pager = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
      requests.push(request);
      return {
        cards: [],
        pages: [
          {
            projectId: null,
            parentThreadId: "launcher",
            totalCount: 1344,
            remaining: 1309,
            before: "cursor-2",
          },
        ],
      };
    }, () => undefined);
    pager.replace([
      {
        projectId: null,
        parentThreadId: "launcher",
        totalCount: 1344,
        remaining: 1334,
        before: "cursor-1",
      },
    ]);
    mocks.pagers.set(ENV_ID, pager);

    const registry = AtomRegistry.make();
    registry.set(
      preferencesAtom,
      AsyncResult.success({
        threadListLaunchGroupsExpanded: { [`${ENV_ID}:launcher`]: true },
      }),
    );

    const initialThreads = [
      makeShell("launcher"),
      ...Array.from({ length: 10 }, (_, i) => makeShell(`child-${i}`, "launcher")),
    ];
    let latest: ReturnType<typeof usePagedThreadList> | undefined;
    const envs = new Set([ENV_ID]);

    function Probe(props: {
      readonly threads: readonly EnvironmentThreadShell[];
      readonly visible: boolean;
      readonly selectedThreadKey?: string | null;
    }) {
      const value = usePagedThreadList({
        threads: props.threads,
        pendingTasks: [],
        environmentId: null,
        projectRefs: null,
        searchQuery: "",
        searchMatches: new Map(),
        settlementEnvironmentIds: envs,
        snoozeEnvironmentIds: envs,
        pinReorderEnvironmentIds: envs,
        activeReorderEnvironmentIds: envs,
        queuedThreadKeys: new Set(),
        connected: [ENV_ID],
        projectKey: null,
        visible: props.visible,
        now: NOW,
        pendingOrder: null,
        shelfPreferencesLoaded: true,
        workingShelfEnabled: false,
        workingShelfExpanded: true,
        snoozedShelfExpanded: true,
        settledShelfExpanded: true,
        selectedThreadKey: props.selectedThreadKey ?? null,
      });
      useLayoutEffect(() => {
        latest = value;
      });
      return null;
    }

    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const root = createRoot(document.createElement("div"));
    try {
      // Hidden list does not fire host reads.
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe threads={initialThreads} visible={false} />
          </RegistryContext.Provider>,
        ),
      );
      expect(requests).toEqual([]);

      // Becoming visible triggers a single initial children read for the saved-expanded group.
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe threads={initialThreads} visible />
          </RegistryContext.Provider>,
        ),
      );
      expect(requests).toEqual([
        { kind: "children", parentThreadId: "launcher", before: "cursor-1" },
      ]);

      // Once 35 children are loaded (10 initial + 25 fetched), the rendered window stays capped at 25!
      const loaded35 = [
        makeShell("launcher"),
        ...Array.from({ length: 35 }, (_, i) => makeShell(`child-${i}`, "launcher")),
      ];
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe threads={loaded35} visible />
          </RegistryContext.Provider>,
        ),
      );
      // 1 launcher + 25 children = 26 rows (NOT 36!), with +25 more for the remaining 10 loaded + 1309 unsent.
      expect(latest?.layout.items).toHaveLength(26);
      expect(latest?.layout.launchMarkers?.at(-1)?.entry).toMatchObject({
        kind: "launch-more",
        hidden: 1319,
      });
      // No second duplicate request fired once >= 25 children are loaded.
      expect(requests).toHaveLength(1);
    } finally {
      await act(async () => root.unmount());
      registry.dispose();
    }
  });

  it("caps route-expanded launch groups at the 25-row page window and auto-reads when fewer than 25 are loaded", async () => {
    const requests: ProjectCardRequest[] = [];
    const pager = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
      requests.push(request);
      return {
        cards: [],
        pages: [
          {
            projectId: null,
            parentThreadId: "launcher",
            totalCount: 80,
            remaining: 45,
            before: "cursor-2",
          },
        ],
      };
    }, () => undefined);
    pager.replace([
      {
        projectId: null,
        parentThreadId: "launcher",
        totalCount: 80,
        remaining: 70,
        before: "cursor-1",
      },
    ]);
    mocks.pagers.set(ENV_ID, pager);

    const registry = AtomRegistry.make();
    // Group is NOT saved-expanded; only opened because a deep-linked child is selected.
    registry.set(preferencesAtom, AsyncResult.success({}));

    const initialThreads = [
      makeShell("launcher"),
      ...Array.from({ length: 10 }, (_, i) => makeShell(`child-${i}`, "launcher")),
    ];
    let latest: ReturnType<typeof usePagedThreadList> | undefined;
    const envs = new Set([ENV_ID]);

    function Probe(props: { readonly threads: readonly EnvironmentThreadShell[] }) {
      const value = usePagedThreadList({
        threads: props.threads,
        pendingTasks: [],
        environmentId: null,
        projectRefs: null,
        searchQuery: "",
        searchMatches: new Map(),
        settlementEnvironmentIds: envs,
        snoozeEnvironmentIds: envs,
        pinReorderEnvironmentIds: envs,
        activeReorderEnvironmentIds: envs,
        queuedThreadKeys: new Set(),
        connected: [ENV_ID],
        projectKey: null,
        visible: true,
        now: NOW,
        pendingOrder: null,
        shelfPreferencesLoaded: true,
        workingShelfEnabled: false,
        workingShelfExpanded: true,
        snoozedShelfExpanded: true,
        settledShelfExpanded: true,
        selectedThreadKey: `${ENV_ID}:child-0`,
      });
      useLayoutEffect(() => {
        latest = value;
      });
      return null;
    }

    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const root = createRoot(document.createElement("div"));
    try {
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe threads={initialThreads} />
          </RegistryContext.Provider>,
        ),
      );
      // Route-expanded group with only 10 loaded children triggers the initial children page read.
      expect(requests).toEqual([
        { kind: "children", parentThreadId: "launcher", before: "cursor-1" },
      ]);

      // Even if 60 children are loaded in memory, route-expanded group stays capped at the 25-row page window (+1 if selected is past 25).
      const loaded60 = [
        makeShell("launcher"),
        ...Array.from({ length: 60 }, (_, i) => makeShell(`child-${i}`, "launcher")),
      ];
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe threads={loaded60} />
          </RegistryContext.Provider>,
        ),
      );
      expect(latest?.layout.items.length).toBeLessThanOrEqual(27);
      expect(latest?.layout.launchMarkers?.some((m) => m.entry.kind === "launch-more")).toBe(true);
    } finally {
      await act(async () => root.unmount());
      registry.dispose();
    }
  });

  it("emits zero-loaded launch markers when unsent > 0, triggers initial read, and re-arms on pager replacement without failure loops", async () => {
    const requests1: ProjectCardRequest[] = [];
    const pager1 = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
      requests1.push(request);
      throw new Error("transient disconnect");
    }, () => undefined);
    pager1.replace([
      {
        projectId: null,
        parentThreadId: "launcher",
        totalCount: 30,
        remaining: 30,
        before: "cursor-1",
      },
    ]);
    mocks.pagers.set(ENV_ID, pager1);

    const registry = AtomRegistry.make();
    registry.set(
      preferencesAtom,
      AsyncResult.success({
        threadListLaunchGroupsExpanded: { [`${ENV_ID}:launcher`]: true },
      }),
    );

    const onlyParent = [makeShell("launcher")];
    let latest: ReturnType<typeof usePagedThreadList> | undefined;
    const envs = new Set([ENV_ID]);

    function Probe(props: { readonly connected: readonly EnvironmentId[] }) {
      const value = usePagedThreadList({
        threads: onlyParent,
        pendingTasks: [],
        environmentId: null,
        projectRefs: null,
        searchQuery: "",
        searchMatches: new Map(),
        settlementEnvironmentIds: envs,
        snoozeEnvironmentIds: envs,
        pinReorderEnvironmentIds: envs,
        activeReorderEnvironmentIds: envs,
        queuedThreadKeys: new Set(),
        connected: props.connected,
        projectKey: null,
        visible: true,
        now: NOW,
        pendingOrder: null,
        shelfPreferencesLoaded: true,
        workingShelfEnabled: false,
        workingShelfExpanded: true,
        snoozedShelfExpanded: true,
        settledShelfExpanded: true,
        selectedThreadKey: null,
      });
      useLayoutEffect(() => {
        latest = value;
      });
      return null;
    }

    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const root = createRoot(document.createElement("div"));
    try {
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe connected={[ENV_ID]} />
          </RegistryContext.Provider>,
        ),
      );

      // Even with 0 local children, unsent = 30 emits both launch-group and launch-more markers and triggers one initial read.
      expect(latest?.layout.launchMarkers).toEqual([
        {
          afterIndex: 0,
          entry: expect.objectContaining({
            kind: "launch-group",
            parentKey: `${ENV_ID}:launcher`,
            expanded: true,
            loaded: 0,
            label: "30 threads",
          }),
        },
        {
          afterIndex: 0,
          entry: {
            kind: "launch-more",
            parentKey: `${ENV_ID}:launcher`,
            depth: 0,
            hidden: 30,
          },
        },
      ]);
      // Failed initial read does not loop on the same pager.
      expect(requests1).toHaveLength(1);

      // Simulate disconnect + reconnect with a fresh pager instance: initial read re-arms once cleanly.
      const requests2: ProjectCardRequest[] = [];
      const pager2 = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
        requests2.push(request);
        return {
          cards: [],
          pages: [
            {
              projectId: null,
              parentThreadId: "launcher",
              totalCount: 30,
              remaining: 5,
              before: "cursor-2",
            },
          ],
        };
      }, () => undefined);
      pager2.replace([
        {
          projectId: null,
          parentThreadId: "launcher",
          totalCount: 30,
          remaining: 30,
          before: "cursor-1",
        },
      ]);
      mocks.pagers.set(ENV_ID, pager2);

      await act(async () =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe connected={[]} />
          </RegistryContext.Provider>,
        ),
      );
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe connected={[ENV_ID]} />
          </RegistryContext.Provider>,
        ),
      );

      expect(requests2).toEqual([
        { kind: "children", parentThreadId: "launcher", before: "cursor-1" },
      ]);
    } finally {
      await act(async () => root.unmount());
      registry.dispose();
    }
  });

  it("re-arms initial read on the SAME reused pager after disconnect/reset/replace while 10 children survive in memory", async () => {
    let attempt = 0;
    const requests: ProjectCardRequest[] = [];
    const sharedPager = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
      requests.push(request);
      attempt += 1;
      if (attempt === 1) throw new Error("socket closed");
      return {
        cards: [],
        pages: [
          {
            projectId: null,
            parentThreadId: "launcher",
            totalCount: 40,
            remaining: 5,
            before: "cursor-2",
          },
        ],
      };
    }, () => undefined);
    sharedPager.replace([
      {
        projectId: null,
        parentThreadId: "launcher",
        totalCount: 40,
        remaining: 30,
        before: "cursor-1",
      },
    ]);
    mocks.pagers.set(ENV_ID, sharedPager);

    const registry = AtomRegistry.make();
    registry.set(
      preferencesAtom,
      AsyncResult.success({
        threadListLaunchGroupsExpanded: { [`${ENV_ID}:launcher`]: true },
      }),
    );

    const retainedThreads = [
      makeShell("launcher"),
      ...Array.from({ length: 10 }, (_, i) => makeShell(`child-${i}`, "launcher")),
    ];
    const envs = new Set([ENV_ID]);

    function Probe(props: { readonly connected: readonly EnvironmentId[] }) {
      usePagedThreadList({
        threads: retainedThreads,
        pendingTasks: [],
        environmentId: null,
        projectRefs: null,
        searchQuery: "",
        searchMatches: new Map(),
        settlementEnvironmentIds: envs,
        snoozeEnvironmentIds: envs,
        pinReorderEnvironmentIds: envs,
        activeReorderEnvironmentIds: envs,
        queuedThreadKeys: new Set(),
        connected: props.connected,
        projectKey: null,
        visible: true,
        now: NOW,
        pendingOrder: null,
        shelfPreferencesLoaded: true,
        workingShelfEnabled: false,
        workingShelfExpanded: true,
        snoozedShelfExpanded: true,
        settledShelfExpanded: true,
        selectedThreadKey: null,
      });
      return null;
    }

    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const root = createRoot(document.createElement("div"));
    try {
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe connected={[ENV_ID]} />
          </RegistryContext.Provider>,
        ),
      );
      // Initial read failed once; no failure loop.
      expect(requests).toHaveLength(1);

      // Disconnect + pager reset + reconnect reusing the EXACT SAME ProjectCardPager instance
      // while the 10 children (and therefore the launch-group marker) remain mounted.
      await act(async () => {
        sharedPager.reset();
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe connected={[]} />
          </RegistryContext.Provider>,
        );
      });
      await act(async () => {
        sharedPager.replace([
          {
            projectId: null,
            parentThreadId: "launcher",
            totalCount: 40,
            remaining: 30,
            before: "cursor-1",
          },
        ]);
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe connected={[ENV_ID]} />
          </RegistryContext.Provider>,
        );
      });

      expect(requests).toEqual([
        { kind: "children", parentThreadId: "launcher", before: "cursor-1" },
        { kind: "children", parentThreadId: "launcher", before: "cursor-1" },
      ]);
    } finally {
      await act(async () => root.unmount());
      registry.dispose();
    }
  });

  it("wires active Rust store end-to-end: exact 1,000 launcher count collapsed (0 children loaded), lazy 25-row SQLite expansion without unnecessary host fetch, and exact Show more (N) without host double-counting + omittedCount", async () => {
    const cardMap = new Map<string, RustShellCardRecord>();
    const kvMap = new Map<string, RustShellKvEntry>();
    const native: RustShellStoreNative = {
      start: async () => ({ phase: "active" }),
      getKv: async (k) => kvMap.get(k) ?? null,
      getKvBatch: async (keys) => keys.flatMap((k) => (kvMap.has(k) ? [kvMap.get(k)!] : [])),
      listKvPrefix: async (prefix) => [...kvMap.values()].filter((e) => e.key.startsWith(prefix)),
      putKv: async (key, value, version, updatedAtMs, expiresAtMs) => {
        kvMap.set(key, { key, value, version, updatedAtMs, expiresAtMs });
        return { status: "saved" };
      },
      deleteKv: async (k) => {
        kvMap.delete(k);
        return { status: "saved" };
      },
      pruneExpiredKv: async () => ({ status: "saved" }),
      clearKvPrefix: async (prefix) => {
        for (const k of [...kvMap.keys()]) if (k.startsWith(prefix)) kvMap.delete(k);
        return { status: "saved" };
      },
      clearAllKv: async () => {
        kvMap.clear();
        return { status: "saved" };
      },
      upsertShellCards: async (cards) => {
        for (const c of cards) cardMap.set(`${c.machineId}\0${c.threadId}`, c);
        return { status: "saved" };
      },
      deleteShellCards: async (keys) => {
        for (const k of keys) cardMap.delete(`${k.machineId}\0${k.threadId}`);
        return { status: "saved" };
      },
      syncShellDelta: async (upserts, deletes, kvPuts, kvDeletes) => {
        for (const c of upserts) cardMap.set(`${c.machineId}\0${c.threadId}`, c);
        for (const k of deletes) cardMap.delete(`${k.machineId}\0${k.threadId}`);
        for (const e of kvPuts) kvMap.set(e.key, e);
        for (const k of kvDeletes) kvMap.delete(k);
        return { status: "saved" };
      },
      clearShellMachine: async (machineId) => {
        for (const [k, c] of [...cardMap.entries()]) if (c.machineId === machineId) cardMap.delete(k);
        return { status: "saved" };
      },
      clearAllShellCards: async () => {
        cardMap.clear();
        return { status: "saved" };
      },
      queryShellCards: async (filter, cursor: RustCardQueryCursor | null, limit: number) =>
        queryCardsInMemoryFallback([...cardMap.values()], filter, cursor, limit),
      getShellCards: async (keys: ReadonlyArray<RustShellCardKey>) =>
        keys.flatMap((k) => {
          const rec = cardMap.get(`${k.machineId}\0${k.threadId}`);
          return rec !== undefined ? [rec] : [];
        }),
      shellSummary: async () => summarizeCardsInMemoryFallback([...cardMap.values()]),
      trimMemory: async () => ({
        ran: true,
        closedReaders: 0,
        vacuumedPages: 0,
        walBytesBefore: 0,
        walBytesAfter: 0,
      }),
    };

    const rustStore = createActiveRustShellStore(native);
    setActiveRustShellStore(rustStore);

    const hostRequests: ProjectCardRequest[] = [];
    const pager = new ProjectCardPager(async (request): Promise<ProjectPageAnswer> => {
      hostRequests.push(request);
      return { cards: [], pages: [] };
    }, () => undefined);
    // Simulate a launch_pages/2 host whose launch totalCount covers local + cross-machine children.
    if (
      typeof (pager as { setCrossMachineLaunchSupport?: (v: boolean) => void })
        .setCrossMachineLaunchSupport === "function"
    ) {
      (pager as { setCrossMachineLaunchSupport: (v: boolean) => void }).setCrossMachineLaunchSupport(
        true,
      );
    } else {
      Object.defineProperty(pager, "crossMachineLaunchSupported", {
        value: true,
        configurable: true,
      });
    }

    // Build 1 launcher (GOAT2GOAT) + 200 folded SQLite children (1 running) + 120 ordinary idle roots on proj-1.
    // Host reports 1,000 total children (800 unsent beyond SQLite's 200 -> 1,000 exact total!)
    // AND host ProjectCardPage reports proj-1 has 150 total roots, 100 remaining, omittedCount: 3.
    // Because SQLite already holds 121 roots in proj-1 (120 idle + 1 launcher), host unloaded beyond SQLite
    // is min(100, 150 - 121) = 29 (ZERO double-counting of the 121 roots already in SQLite!).
    const baseMs = Date.parse(NOW);
    const goat2goat = makeShell("goat2goat");
    const projectId = String(goat2goat.projectId);
    const children200: EnvironmentThreadShell[] = Array.from({ length: 200 }, (_, i) => {
      const base = makeShell(`g2g-child-${String(i).padStart(3, "0")}`, "goat2goat");
      const iso = new Date(baseMs - 300_000 - i * 10).toISOString();
      return {
        ...base,
        updatedAt: iso,
        latestUserMessageAt: iso,
        lastVisitedAt: iso,
        ...(i === 150 ? { runtime: { status: "running" as const } } : {}),
      } as EnvironmentThreadShell;
    });
    const idleRoots120: EnvironmentThreadShell[] = Array.from({ length: 120 }, (_, i) => {
      const base = makeShell(`idle-root-${String(i).padStart(3, "0")}`);
      const iso = new Date(baseMs - 600_000 - i * 1_000).toISOString();
      return {
        ...base,
        updatedAt: iso,
        latestUserMessageAt: iso,
        lastVisitedAt: iso,
      };
    });
    const allThreads = [goat2goat, ...children200, ...idleRoots120];
    await syncLiveShellThreadsToRustIndex(rustStore, allThreads, { nowMs: baseMs });

    pager.replace([
      {
        projectId,
        totalCount: 150,
        remaining: 100,
        omittedCount: 3,
        before: "proj-cur-1",
      },
      {
        projectId: null,
        parentThreadId: "goat2goat",
        totalCount: 1000,
        remaining: 990,
        before: "launch-cur-1",
      },
    ]);
    mocks.pagers.set(ENV_ID, pager);

    const registry = AtomRegistry.make();
    registry.set(preferencesAtom, AsyncResult.success({}));

    let latest: ReturnType<typeof usePagedThreadList> | undefined;
    const envs = new Set([ENV_ID]);

    function Probe() {
      const value = usePagedThreadList({
        threads: allThreads,
        pendingTasks: [],
        environmentId: null,
        projectRefs: null,
        searchQuery: "",
        searchMatches: new Map(),
        settlementEnvironmentIds: envs,
        snoozeEnvironmentIds: envs,
        pinReorderEnvironmentIds: envs,
        activeReorderEnvironmentIds: envs,
        queuedThreadKeys: new Set(),
        connected: [ENV_ID],
        projectKey: null,
        visible: true,
        now: NOW,
        pendingOrder: null,
        shelfPreferencesLoaded: true,
        workingShelfEnabled: false,
        workingShelfExpanded: true,
        snoozedShelfExpanded: true,
        settledShelfExpanded: true,
        selectedThreadKey: null,
      });
      useLayoutEffect(() => {
        latest = value;
      });
      return null;
    }

    const flushMicrotasks = async () => {
      for (let i = 0; i < 6; i += 1) {
        await Promise.resolve();
      }
    };

    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const root = createRoot(document.createElement("div"));
    try {
      await act(async () => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe />
          </RegistryContext.Provider>,
        );
        await flushMicrotasks();
      });

      // Collapsed GOAT2GOAT: 0 child rows rendered, exact 1000 threads + 1 running, and NO host children read!
      expect(latest?.layout.items.some((item) => String(item.thread.id).startsWith("g2g-child-"))).toBe(false);
      const collapsedGroup = latest?.layout.launchMarkers?.find(
        (m) => m.entry.kind === "launch-group" && m.entry.parentKey === `${ENV_ID}:goat2goat`,
      );
      expect(collapsedGroup?.entry).toMatchObject({
        kind: "launch-group",
        expanded: false,
        loaded: 0,
        label: "1000 threads · 1 running",
      });
      expect(hostRequests).toEqual([]);

      // Fix 4: Show more (N) reports exact remaining roots (NOT +1!) with ZERO double-counting:
      // 121 SQLite roots total (1 goat2goat family + 120 ordinary idle roots).
      // Page 1 loads 60 roots (1 goat2goat + 59 idle). PREVIEW shows 10 idle -> project.hiddenIdle = 49.
      // sqliteRemainingRoots = 121 - 60 = 61.
      // Host ProjectCardPage has totalCount 150, remaining 100; SQLite already has 121 -> unloaded = 150 - 121 = 29.
      // Host omittedCount = 3.
      // Total hidden = 49 + 61 + 29 + 3 = 142! (10 visible ordinary + 1 family + 142 hidden = 153 = 150 + 3 omitted!)
      expect(latest?.paging.hidden).toBe(142);

      // Expand GOAT2GOAT: lazily queries 25 active-first children from SQLite (ZERO host nextChildren call since SQLite has 200 >= 25!)
      await act(async () => {
        registry.set(
          preferencesAtom,
          AsyncResult.success({
            threadListLaunchGroupsExpanded: { [`${ENV_ID}:goat2goat`]: true },
          }),
        );
        await flushMicrotasks();
      });
      const renderedChildren1 =
        latest?.layout.items.filter((item) => String(item.thread.id).startsWith("g2g-child-")) ?? [];
      expect(renderedChildren1).toHaveLength(25);
      // Running child #150 sorts FIRST!
      expect(renderedChildren1[0]?.thread.id).toBe("g2g-child-150");
      expect(hostRequests).toEqual([]);

      // Tap "+25 more": loads next 25 from SQLite (50 total) still without needing host nextChildren!
      await act(async () => {
        latest?.launchGroups.showAll(`${ENV_ID}:goat2goat`);
        await flushMicrotasks();
      });
      const renderedChildren2 =
        latest?.layout.items.filter((item) => String(item.thread.id).startsWith("g2g-child-")) ?? [];
      expect(renderedChildren2).toHaveLength(50);
      expect(hostRequests).toEqual([]);
      const moreMarker = latest?.layout.launchMarkers?.find(
        (m) => m.entry.kind === "launch-more" && m.entry.parentKey === `${ENV_ID}:goat2goat`,
      );
      expect(moreMarker?.entry).toMatchObject({ kind: "launch-more", hidden: 950 });
    } finally {
      await act(async () => {
        root.unmount();
        setActiveRustShellStore(null);
        await flushMicrotasks();
      });
      registry.dispose();
    }
  });

  it("P1-3, P1-6, P2-3: skips launcherKey queries on legacy v2 Rust stores, avoids re-querying expanded children on streaming threadByKey ticks, and requires localOnly for local-machine listWindow omittedCount", async () => {
    const flushMicrotasks = async () => {
      for (let i = 0; i < 6; i += 1) {
        await Promise.resolve();
      }
    };

    const makeMockNative = (opts: { readonly legacyV2: boolean }) => {
      const kvMap = new Map<string, RustShellKvEntry>();
      const cardMap = new Map<string, RustShellCardRecord>();
      const launcherKeyQueries: Array<string> = [];
      const native: RustShellStoreNative = {
        start: async () => undefined,
        getKv: async (key) => kvMap.get(key) ?? null,
        getKvBatch: async (keys) => keys.flatMap((k) => (kvMap.has(k) ? [kvMap.get(k)!] : [])),
        listKvPrefix: async () => [],
        putKv: async (key, value, version, updatedAtMs, expiresAtMs) => {
          kvMap.set(key, { key, value, version, updatedAtMs, expiresAtMs });
          return { status: "saved" };
        },
        deleteKv: async (key) => {
          kvMap.delete(key);
          return { status: "saved" };
        },
        pruneExpiredKv: async () => ({ status: "saved" }),
        clearKvPrefix: async () => ({ status: "saved" }),
        clearAllKv: async () => ({ status: "saved" }),
        upsertShellCards: async (cards) => {
          for (const c of cards) cardMap.set(`${c.machineId}\0${c.threadId}`, c);
          return { status: "saved" };
        },
        deleteShellCards: async (keys) => {
          for (const k of keys) cardMap.delete(`${k.machineId}\0${k.threadId}`);
          return { status: "saved" };
        },
        syncShellDelta: async (upserts, deletes, kvPuts, kvDeletes) => {
          for (const c of upserts) cardMap.set(`${c.machineId}\0${c.threadId}`, c);
          for (const k of deletes) cardMap.delete(`${k.machineId}\0${k.threadId}`);
          for (const e of kvPuts) kvMap.set(e.key, e);
          for (const k of kvDeletes) kvMap.delete(k);
          return { status: "saved" };
        },
        clearShellMachine: async (machineId) => {
          for (const [k, c] of [...cardMap.entries()]) if (c.machineId === machineId) cardMap.delete(k);
          return { status: "saved" };
        },
        clearAllShellCards: async () => {
          cardMap.clear();
          return { status: "saved" };
        },
        queryShellCards: async (filter, cursor: RustCardQueryCursor | null, limit: number) => {
          if (filter.launcherKey != null) {
            launcherKeyQueries.push(filter.launcherKey);
          }
          return queryCardsInMemoryFallback([...cardMap.values()], filter, cursor, limit);
        },
        ...(opts.legacyV2
          ? {}
          : {
              getShellCards: async (keys: ReadonlyArray<RustShellCardKey>) =>
                keys.flatMap((k) => {
                  const rec = cardMap.get(`${k.machineId}\0${k.threadId}`);
                  return rec !== undefined ? [rec] : [];
                }),
            }),
        shellSummary: async () => {
          const full = summarizeCardsInMemoryFallback([...cardMap.values()]);
          if (opts.legacyV2) {
            return {
              totalCards: full.totalCards,
              archivedCards: full.archivedCards,
              totalRunning: full.totalRunning,
              totalNeedsYou: full.totalNeedsYou,
              machines: full.machines.map(({ rootCards: _drop, ...m }) => m),
            };
          }
          return full;
        },
        trimMemory: async () => ({
          ran: true,
          closedReaders: 0,
          vacuumedPages: 0,
          walBytesBefore: 0,
          walBytesAfter: 0,
        }),
      };
      return { native, launcherKeyQueries };
    };

    const baseMs = Date.parse(NOW);
    const parent = makeShell("launcher");
    const child = makeShell("child-0", "launcher");
    const envs = new Set([ENV_ID]);

    const pager = new ProjectCardPager(async () => ({ cards: [], pages: [] }), () => undefined);
    const listListeners = new Set<() => void>();
    const origSubscribe = pager.subscribe;
    Object.defineProperty(pager, "subscribe", {
      value: (listener: () => void) => {
        listListeners.add(listener);
        const unsub = origSubscribe(listener);
        return () => {
          listListeners.delete(listener);
          unsub();
        };
      },
      configurable: true,
    });
    let currentListWindow: {
      readonly request: { readonly kind: "list"; readonly nodeId?: string; readonly localOnly?: boolean };
      readonly totalCount: number;
      readonly remaining: number;
      readonly omittedCount: number;
      readonly partial: boolean;
      readonly loading: boolean;
      readonly failed: boolean;
    } | null = null;
    Object.defineProperty(pager, "getListSnapshot", {
      value: () => currentListWindow,
      configurable: true,
    });
    mocks.pagers.set(ENV_ID, pager);

    // Part 1 (P1-3): Legacy v2 native store (no totalRoots/launchers) must NEVER issue launcherKey queries when expanded!
    const v2Mock = makeMockNative({ legacyV2: true });
    const v2Store = createActiveRustShellStore(v2Mock.native);
    setActiveRustShellStore(v2Store);
    await syncLiveShellThreadsToRustIndex(v2Store, [parent, child], { nowMs: baseMs });

    const registry = AtomRegistry.make();
    registry.set(
      preferencesAtom,
      AsyncResult.success({
        threadListLaunchGroupsExpanded: { [`${ENV_ID}:launcher`]: true },
      }),
    );

    let latest: ReturnType<typeof usePagedThreadList> | undefined;
    function Probe(props: {
      readonly threads: readonly EnvironmentThreadShell[];
      readonly environmentId: EnvironmentId | null;
    }) {
      const value = usePagedThreadList({
        threads: props.threads,
        pendingTasks: [],
        environmentId: props.environmentId,
        projectRefs: null,
        searchQuery: "",
        searchMatches: new Map(),
        settlementEnvironmentIds: envs,
        snoozeEnvironmentIds: envs,
        pinReorderEnvironmentIds: envs,
        activeReorderEnvironmentIds: envs,
        queuedThreadKeys: new Set(),
        connected: [ENV_ID],
        projectKey: null,
        visible: true,
        now: NOW,
        pendingOrder: null,
        shelfPreferencesLoaded: true,
        workingShelfEnabled: false,
        workingShelfExpanded: true,
        snoozedShelfExpanded: true,
        settledShelfExpanded: true,
        selectedThreadKey: null,
      });
      useLayoutEffect(() => {
        latest = value;
      });
      return null;
    }

    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const root = createRoot(document.createElement("div"));
    try {
      await act(async () => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe threads={[parent, child]} environmentId={null} />
          </RegistryContext.Provider>,
        );
        await flushMicrotasks();
      });
      expect(v2Mock.launcherKeyQueries).toEqual([]);

      // Part 2 (P1-6): Under v3 store, streaming updates to an unrelated shell (or even the child's
      // title when storeRevision hasn't bumped) must NOT re-query `launcherKey`, while expanded
      // children synchronously reflect the updated shell via `useMemo`!
      const v3Mock = makeMockNative({ legacyV2: false });
      const v3Store = createActiveRustShellStore(v3Mock.native);
      // Freeze live index bump for streaming-only ticks by capturing the initial revision after sync
      await syncLiveShellThreadsToRustIndex(v3Store, [parent, child], { nowMs: baseMs });
      // Stub `upsertLiveCards` to no-op on subsequent ticks so we isolate `threadByKey` identity changes
      const origUpsertLive = v3Store.cardSync.upsertLiveCards;
      let allowLiveBump = false;
      (v3Store.cardSync as { upsertLiveCards: typeof origUpsertLive }).upsertLiveCards = async (
        ...args
      ) =>
        allowLiveBump && origUpsertLive !== undefined
          ? origUpsertLive(...args)
          : { status: "deferred" as const, reason: "test-streaming-tick" };
      await act(async () => {
        setActiveRustShellStore(v3Store);
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe threads={[parent, child]} environmentId={null} />
          </RegistryContext.Provider>,
        );
        await flushMicrotasks();
      });
      expect(v3Mock.launcherKeyQueries).toEqual([`${ENV_ID}:launcher`]);

      // Stream 3 ticks creating new `threads` & `threadByKey` references with updated child title!
      for (let tick = 1; tick <= 3; tick += 1) {
        const updatedChild = { ...child, title: `Streamed Title #${tick}` };
        await act(async () => {
          root.render(
            <RegistryContext.Provider value={registry}>
              <Probe threads={[parent, updatedChild]} environmentId={null} />
            </RegistryContext.Provider>,
          );
          await flushMicrotasks();
        });
      }
      // ZERO additional SQLite launcherKey queries across all 3 streaming ticks!
      expect(v3Mock.launcherKeyQueries).toHaveLength(1);
      // Expanded child synchronously reflects the latest streamed title from `threadByKey`!
      const renderedChild = latest?.layout.items.find((item) => String(item.thread.id) === "child-0");
      expect(renderedChild?.thread.title).toBe("Streamed Title #3");

      // Part 3 (P2-3): When viewing the local machine (`environmentId = ENV_ID`, so `transport !== null && node === undefined`),
      // a fleet-wide `listWindow` (`localOnly` absent) must NOT add `omittedCount`; `localOnly: true` MUST add it!
      allowLiveBump = true;
      await act(async () => {
        setActiveRustShellStore(null);
        currentListWindow = {
          request: { kind: "list" },
          totalCount: 50,
          remaining: 0,
          omittedCount: 7,
          partial: true,
          loading: false,
          failed: false,
        };
        for (const notify of listListeners) notify();
        root.render(
          <RegistryContext.Provider value={registry}>
            <Probe threads={[parent]} environmentId={ENV_ID} />
          </RegistryContext.Provider>,
        );
        await flushMicrotasks();
      });
      expect(latest?.paging.hidden).toBe(0);

      await act(async () => {
        currentListWindow = {
          ...currentListWindow!,
          request: { kind: "list", localOnly: true },
        };
        for (const notify of listListeners) notify();
        await flushMicrotasks();
      });
      expect(latest?.paging.hidden).toBe(7);
    } finally {
      await act(async () => {
        root.unmount();
        setActiveRustShellStore(null);
        await flushMicrotasks();
      });
      registry.dispose();
    }
  });
});
