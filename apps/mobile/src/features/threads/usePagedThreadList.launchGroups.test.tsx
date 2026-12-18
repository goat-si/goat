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
});
