// @vitest-environment jsdom

import { encodeRemoteMachineThreadId } from "@goat2/client";
import { RegistryContext } from "@effect/atom-react";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { AtomRegistry } from "effect/reactivity";
import { act, memo, Profiler } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { makeThreadShellFixture } from "../../test-fixtures";

vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentThreadShells: {
      quietThreadShellsAtom: Atom.make([]).pipe(Atom.keepAlive),
      goatBotObservationThreadKeysAtom: Atom.make(new Set<string>()).pipe(Atom.keepAlive),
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
vi.mock("../threads/remoteLauncherReads", () => ({ useRemoteLauncherReads: () => {} }));

import { threadListV2ListItemsAreEqual, type ThreadListV2ListItem } from "../threads/threadListV2";
import { useThreadListV2 } from "../threads/useThreadListV2";

const env = EnvironmentId.make("env-isolation");
const environments = new Set([env]);
const emptySet = new Set<string>();
const emptyMap = new Map<string, unknown>();
const pendingTasks = [] as const;
const NOW = "2026-06-02T00:00:00.000Z";
const shells = Array.from({ length: 120 }, (_, index) => makeThreadShellFixture({
  hasPendingApprovals: index === 118,
  environmentId: env, id: ThreadId.make(index % 2 ? encodeRemoteMachineThreadId("peer", "thread-" + index) : "thread-" + index), title: `Thread ${index}`,
}));

describe("Home list render isolation", () => {
  it("keeps untouched visible rows stable when one shell streams", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(NOW));
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const registry = AtomRegistry.make();
    const root = createRoot(document.createElement("div"));
    const commits = vi.fn();
    const headers = vi.fn();
    const counts = new Map<string, number>();
    const Row = memo(({ item }: { item: ThreadListV2ListItem }) => {
      if (item.type !== "v2-thread") {
        headers(item.type);
        return null;
      }
      const id = String(item.item.thread.id);
      counts.set(id, (counts.get(id) ?? 0) + 1);
      return <span>{item.item.thread.title}</span>;
    }, (a, b) => threadListV2ListItemsAreEqual(a.item, b.item));
    function List({ threads, now }: { threads: readonly EnvironmentThreadShell[]; now: string }) {
      const { items } = useThreadListV2({
        threads, pendingTasks, environmentId: null, projectRefs: null, searchQuery: "",
        searchMatches: emptyMap, settlementEnvironmentIds: environments,
        snoozeEnvironmentIds: environments, pinReorderEnvironmentIds: environments,
        activeReorderEnvironmentIds: environments, queuedThreadKeys: emptySet,
        settledLimit: 30, now, pendingOrder: null, shelfPreferencesLoaded: true,
        workingShelfEnabled: false, workingShelfExpanded: true, snoozedShelfExpanded: true,
        settledShelfExpanded: true, selectedThreadKey: null,
      });
      return <>{items.map((item) => <Row key={item.key} item={item} />)}</>;
    }
    const render = (threads: readonly EnvironmentThreadShell[], now = NOW) => root.render(
      <RegistryContext.Provider value={registry}><Profiler id="list" onRender={commits}><List threads={threads} now={now} /></Profiler></RegistryContext.Provider>,
    );
    try {
      await act(async () => render(shells));
      expect(counts.size).toBe(120);
      expect(headers).toHaveBeenCalledWith("v2-priority-header");
      expect(headers).toHaveBeenCalledWith("v2-threads-header");
      expect([...counts.values()]).toEqual(Array(120).fill(1));
      const changed = shells.map((thread, index) => index === 0
        ? { ...thread, updatedAt: "2026-06-02T00:00:01.000Z", source: { ...thread.source, latestAnswerExcerpt: "Streaming update" } }
        : thread);
      await act(async () => render(changed));
      expect(counts.get("thread-0")).toBe(2);
      expect([...counts.entries()].filter(([id]) => id !== "thread-0").map(([, count]) => count))
        .toEqual(Array(119).fill(1));
      commits.mockClear();
      headers.mockClear();
      counts.clear();
      let current = changed;
      for (let i = 0; i < 30; i++) {
        current = current.map((thread, index) => index === i ? {
          ...thread, title: "Changed " + i,
          source: { ...thread.source, status: i % 2 ? "running" as const : "idle" as const,
            seq: i + 1, contextUsage: { usedTokens: i + 1 } },
        } : thread);
        await act(async () => render(current));
      }
      expect(commits).toHaveBeenCalledTimes(30);
      expect([...counts.values()]).toEqual(Array(30).fill(1));
      expect(headers).not.toHaveBeenCalled();
    } finally {
      await act(async () => root.unmount());
      registry.dispose();
      vi.unstubAllGlobals();
      vi.useRealTimers();
    }
  });
});
