import { RegistryContext } from "@effect/atom-react";
import { goatBotObservationThreadKeys } from "@goat2/client-runtime/state/threads";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

import type { Preferences } from "../../persistence/mobile-preferences";
import { makeThreadShellFixture } from "../../test-fixtures";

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
function isListedSettled() {
  return true;
}
function unloadedSettledCount() {
  return 0;
}
// Older settled pages are network-backed; every loaded settled row is listed here.
vi.mock("../../state/olderSettledShelf", () => ({
  useOlderSettledShelf: () => ({ isListed: isListedSettled, unloadedCount: unloadedSettledCount }),
  useOlderSettledShelfGrowth: () => {},
}));
// Launcher family reads go through the live connection runtime.
vi.mock("./remoteLauncherReads", () => ({ useRemoteLauncherReads: () => {} }));

import { mobilePreferencesAtom } from "../../state/preferences";
import { environmentThreadShells } from "../../state/threads";
import { useThreadListV2 } from "./useThreadListV2";
import * as launchFold from "./threadListV2LaunchFold";

const observationKeysAtom =
  environmentThreadShells.goatBotObservationThreadKeysAtom as Atom.Writable<ReadonlySet<string>>;
const preferencesAtom = mobilePreferencesAtom as Atom.Writable<
  AsyncResult.AsyncResult<Preferences>
>;

const environmentId = EnvironmentId.make("environment-1");
const NOW = "2026-06-02T00:00:00.000Z";
const SESSION = "goat-bot-session:conversation";

function thread(
  id: string,
  overrides: Partial<EnvironmentThreadShell> = {},
  launchedBy?: { readonly by: string; readonly via: "thread_launch" | "delegate_task" },
): EnvironmentThreadShell {
  const shell = makeThreadShellFixture({
    environmentId,
    id: ThreadId.make(id),
    title: id,
    ...overrides,
  });
  if (launchedBy === undefined) return shell;
  return {
    ...shell,
    source: {
      ...shell.source,
      launchedBy: {
        kind: "launch",
        threadId: ThreadId.make(launchedBy.by),
        environmentId: null,
        environmentLabel: null,
        threadTitle: null,
        via: launchedBy.via,
      },
    },
  };
}

const threads = [
  thread("mine"),
  thread(SESSION),
  thread("observer", {}, { by: SESSION, via: "delegate_task" }),
  thread("coding", {}, { by: SESSION, via: "thread_launch" }),
  thread("goat-bot-session:snoozed", { snoozedUntil: "2026-06-03T00:00:00.000Z" }),
  thread("settled-observer", { settledOverride: "settled" }, { by: SESSION, via: "delegate_task" }),
  thread("settled-mine", { settledOverride: "settled" }),
];

type ListResult = ReturnType<typeof useThreadListV2>;

async function renderList(searchQuery = "") {
  const registry = AtomRegistry.make();
  registry.set(observationKeysAtom, goatBotObservationThreadKeys({ threads }));
  const environments = new Set([environmentId]);
  let result: ListResult | undefined;
  function List() {
    const value = useThreadListV2({
      threads,
      pendingTasks: [],
      environmentId: null,
      projectRefs: null,
      searchQuery,
      searchMatches: new Map(),
      settlementEnvironmentIds: environments,
      snoozeEnvironmentIds: environments,
      pinReorderEnvironmentIds: environments,
      activeReorderEnvironmentIds: environments,
      queuedThreadKeys: new Set(),
      settledLimit: 10,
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
      result = value;
    });
    return null;
  }
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement("div"));
  await act(async () =>
    root.render(
      <RegistryContext.Provider value={registry}>
        <List />
      </RegistryContext.Provider>,
    ),
  );
  const read = () => {
    if (result === undefined) throw new Error("the list did not render");
    return {
      ids: result.layout.items.map((item) => String(item.thread.id)).toSorted(),
      launchGroups: (result.layout.launchMarkers ?? []).map((marker) => marker.entry.parentKey),
      snoozedCount: result.layout.snoozedCount,
      settledCount: result.layout.settledCount,
    };
  };
  const showBotThreads = (shown: boolean) =>
    act(() => registry.set(preferencesAtom, AsyncResult.success({ showGoatBotThreads: shown })));
  return {
    read,
    showBotThreads,
    publishShells: (shells: ReadonlyArray<EnvironmentThreadShell>) => act(() => registry.set(
      environmentThreadShells.quietThreadShellsAtom as Atom.Writable<ReadonlyArray<EnvironmentThreadShell>>, shells)),
    [Symbol.asyncDispose]: () => act(async () => root.unmount()),
  };
}

describe("mobile thread list with GOAT Bot threads", () => {
  // Web #4739's leak: once the fold's hold ended, a bot's finished coding thread showed up in Threads.
  it("keeps a bot's coding thread out of the list after its run ends and the fold's hold expires", async () => {
    vi.useFakeTimers();
    try {
      await using list = await renderList();
      const coding = threads.find((entry) => entry.id === "coding")!;
      const running = { ...coding, source: { ...coding.source, botWorkKind: "coding", activeRunId: "run" as never } };
      list.publishShells([running]);
      expect(list.read().ids).not.toContain("coding");
      list.publishShells([{ ...running, source: { ...running.source, activeRunId: null } }]);
      expect(list.read().ids).not.toContain("coding");
      act(() => vi.advanceTimersByTime(2500));
      expect(list.read().ids).not.toContain("coding");
      expect(list.read().ids).toContain("mine");
    } finally { vi.useRealTimers(); }
  });
  it("lists a bot's coding thread once the fold lets it go while this device shows GOAT Bot threads", async () => {
    vi.useFakeTimers();
    try {
      await using list = await renderList();
      await list.showBotThreads(true);
      const mine = threads.find((entry) => entry.id === "mine")!;
      const running = { ...mine, source: { ...mine.source, botWorkKind: "coding", activeRunId: "run" as never } };
      list.publishShells([running]);
      expect(list.read().ids).not.toContain("mine");
      list.publishShells([{ ...running, source: { ...running.source, activeRunId: null } }]);
      expect(list.read().ids).not.toContain("mine");
      act(() => vi.advanceTimersByTime(2500));
      expect(list.read().ids).toContain("mine");
    } finally { vi.useRealTimers(); }
  });
  it("leaves a folded coding thread to the fold even while this device shows GOAT Bot threads", async () => {
    await using list = await renderList();
    await list.showBotThreads(true);
    expect(list.read().ids).toContain("mine");
    // A bot's coding thread the list would otherwise show at top level.
    const mine = threads.find((entry) => entry.id === "mine")!;
    const running = { ...mine, source: { ...mine.source, botWorkKind: "coding", activeRunId: "run" as never } };
    list.publishShells([running]);
    expect(list.read().ids).not.toContain("mine");
  });
  it("lists no GOAT Bot threads, in any shelf, work the bot launched included", async () => {
    await using list = await renderList();
    expect(list.read()).toEqual({
      ids: ["mine", "settled-mine"],
      launchGroups: [],
      snoozedCount: 0,
      settledCount: 1,
    });
  });

  it("still finds a hidden observation thread by search", async () => {
    await using list = await renderList("observer");
    expect(list.read().ids).toEqual(["observer", "settled-observer"]);
  });

  it("lists them again while this device shows GOAT Bot threads, with the bot's work folded under its session", async () => {
    await using list = await renderList();
    await list.showBotThreads(true);
    expect(list.read()).toEqual({
      ids: [
        "goat-bot-session:conversation",
        "goat-bot-session:snoozed",
        "mine",
        "observer",
        "settled-mine",
        "settled-observer",
      ],
      launchGroups: [`${environmentId}:${SESSION}`],
      snoozedCount: 1,
      settledCount: 2,
    });
    await list.showBotThreads(false);
    expect(list.read().ids).toEqual(["mine", "settled-mine"]);
  });
});

it("reuses the thread layout and rows across unrelated navigation renders", async () => {
  const fold = vi.spyOn(launchFold, "threadListV2ReorderExcludedKeys");
  using _fold = { [Symbol.dispose]: () => fold.mockRestore() };
  const registry = AtomRegistry.make();
  using _registry = { [Symbol.dispose]: () => registry.dispose() };
  const environments = new Set([environmentId]);
  const input: Parameters<typeof useThreadListV2>[0] = {
    threads,
    pendingTasks: [],
    environmentId: null,
    projectRefs: null,
    searchQuery: "",
    searchMatches: new Map(),
    settlementEnvironmentIds: environments,
    snoozeEnvironmentIds: environments,
    pinReorderEnvironmentIds: environments,
    activeReorderEnvironmentIds: environments,
    queuedThreadKeys: new Set(),
    settledLimit: 10,
    now: NOW,
    pendingOrder: null,
    shelfPreferencesLoaded: true,
    workingShelfEnabled: false,
    workingShelfExpanded: true,
    snoozedShelfExpanded: true,
    settledShelfExpanded: true,
    selectedThreadKey: null,
  };
  let result: ListResult | undefined;
  function List() {
    const value = useThreadListV2(input);
    useLayoutEffect(() => {
      result = value;
    });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  using _root = { [Symbol.dispose]: () => act(() => root.unmount()) };
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  using _globals = { [Symbol.dispose]: () => vi.unstubAllGlobals() };
  const render = (tab: string) =>
    root.render(
      <RegistryContext.Provider value={registry}>
        <List />
        <span>{tab}</span>
      </RegistryContext.Provider>,
    );
  await act(async () => render("threads"));
  const initial = result!;
  const calls = fold.mock.calls.length;
  await act(async () => render("settings"));
  expect(fold.mock.calls.length).toBe(calls);
  expect(result!.layout).toBe(initial.layout);
  expect(result!.items).toBe(initial.items);
});
