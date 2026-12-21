import { describe, expect, it } from "vite-plus/test";
import { ProjectCardPager } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";

import {
  expandedGroupsNeedingInitialRead,
  launchHeldSources,
  launchPagesByRowKey,
  opensWithLaunchRead,
} from "./launchPages";

describe("launchPagesByRowKey", () => {
  it("keys each launch page by the launcher's row, remote machines included, and skips finished ones", () => {
    const pager = new ProjectCardPager(async () => ({ cards: [], pages: [] }), () => undefined);
    const id = "home" as EnvironmentId;
    const launches = [
      { projectId: null, parentThreadId: "local-launcher", totalCount: 30, remaining: 20, before: "a", loading: false, failed: false, sort: "settled" },
      { projectId: null, nodeId: "peer", parentThreadId: "remote-launcher", totalCount: 1344, remaining: 1334, before: "b", loading: false, failed: false, sort: "settled" },
      { projectId: null, parentThreadId: "done", totalCount: 10, remaining: 0, before: null, loading: false, failed: false, sort: "settled" },
    ];
    const { unsent, targets } = launchPagesByRowKey([{ id, pager, launches }]);
    expect([...unsent]).toEqual([
      ["home:local-launcher", 20],
      [expect.stringMatching(/^home:.*remote-launcher/), 1334],
    ]);
    const remoteKey = [...targets.keys()][1]!;
    expect(targets.get(remoteKey)).toMatchObject({ threadId: "remote-launcher", nodeId: "peer" });
    expect(targets.get("home:local-launcher")).toMatchObject({ threadId: "local-launcher", nodeId: undefined });
  });

  it("searches unscoped only where launchers hold back threads", () => {
    const pager = new ProjectCardPager(async () => ({ cards: [], pages: [] }), () => undefined);
    const page = (nodeId: string | undefined, remaining: number) =>
      ({ projectId: null, parentThreadId: "l", totalCount: 30, remaining, before: remaining ? "c" : null, loading: false, failed: false, sort: "settled", ...(nodeId ? { nodeId } : {}) });
    const home = "home" as EnvironmentId;
    const done = "done" as EnvironmentId;
    const sources = [{ id: home, pager, launches: [page("peer", 20)] }, { id: done, pager, launches: [page(undefined, 0)] }];
    expect([...launchHeldSources(sources, null, false)]).toEqual([home]);
    expect([...launchHeldSources(sources, "peer", true)]).toEqual([home]);
    expect([...launchHeldSources(sources, "other", true)]).toEqual([]);
  });

  it("reads a page when a group opens with fewer than 25 threads here", () => {
    expect(opensWithLaunchRead(10)).toBe(true);
    expect(opensWithLaunchRead(undefined)).toBe(true);
    expect(opensWithLaunchRead(25)).toBe(false);
  });

  it("selects only expanded groups with fewer than 25 loaded rows and non-loading/non-failed launch pages", () => {
    const pager = new ProjectCardPager(async () => ({ cards: [], pages: [] }), () => undefined);
    const id = "home" as EnvironmentId;
    const { targets } = launchPagesByRowKey([
      {
        id,
        pager,
        launches: [
          { projectId: null, parentThreadId: "saved-open", totalCount: 100, remaining: 90, before: "c1", loading: false, failed: false, sort: "settled" },
          { projectId: null, parentThreadId: "collapsed", totalCount: 100, remaining: 90, before: "c2", loading: false, failed: false, sort: "settled" },
          { projectId: null, parentThreadId: "already-full", totalCount: 100, remaining: 75, before: "c3", loading: false, failed: false, sort: "settled" },
          { projectId: null, parentThreadId: "busy", totalCount: 100, remaining: 90, before: "c4", loading: true, failed: false, sort: "settled" },
          { projectId: null, parentThreadId: "errored", totalCount: 100, remaining: 90, before: "c5", loading: false, failed: true, sort: "settled" },
        ],
      },
    ]);
    const markers = [
      { afterIndex: 0, entry: { kind: "launch-group" as const, parentKey: "home:saved-open", depth: 0, label: "100 threads", states: [], expanded: true, loaded: 10 } },
      { afterIndex: 1, entry: { kind: "launch-group" as const, parentKey: "home:collapsed", depth: 0, label: "100 threads", states: [], expanded: false, loaded: 10 } },
      { afterIndex: 2, entry: { kind: "launch-group" as const, parentKey: "home:already-full", depth: 0, label: "100 threads", states: [], expanded: true, loaded: 25 } },
      { afterIndex: 3, entry: { kind: "launch-group" as const, parentKey: "home:busy", depth: 0, label: "100 threads", states: [], expanded: true, loaded: 10 } },
      { afterIndex: 4, entry: { kind: "launch-group" as const, parentKey: "home:errored", depth: 0, label: "100 threads", states: [], expanded: true, loaded: 10 } },
    ];
    expect(expandedGroupsNeedingInitialRead(markers, targets).map((entry) => entry.rowKey)).toEqual([
      "home:saved-open",
    ]);
  });

  it("exposes crossMachine capability per row key and subtracts unfolded counts when checking SQLite availability", () => {
    const v1Pager = new ProjectCardPager(async () => ({ cards: [], pages: [] }), () => undefined);
    const v2Pager = new ProjectCardPager(async () => ({ cards: [], pages: [] }), () => undefined);
    Object.defineProperty(v2Pager, "crossMachineLaunchSupported", { value: true, configurable: true });
    const env1 = "env-1" as EnvironmentId;
    const env2 = "env-2" as EnvironmentId;
    const result = launchPagesByRowKey([
      {
        id: env1,
        pager: v1Pager,
        launches: [
          { projectId: null, parentThreadId: "l1", totalCount: 100, remaining: 90, before: "c1", loading: false, failed: false, sort: "settled" },
        ],
      },
      {
        id: env2,
        pager: v2Pager,
        launches: [
          { projectId: null, parentThreadId: "l2", totalCount: 100, remaining: 90, before: "c2", loading: false, failed: false, sort: "settled" },
        ],
      },
    ]);
    expect(result.crossMachine.get("env-1:l1")).toBe(false);
    expect(result.crossMachine.get("env-2:l2")).toBe(true);

    // Rollup says 26 total cards in SQLite, but 5 unfolded into top-level roots -> only 21 folded remain (< 25 page) -> needs initial read!
    const markers = [
      { afterIndex: 0, entry: { kind: "launch-group" as const, parentKey: "env-2:l2", depth: 0, label: "100 threads", states: [], expanded: true, loaded: 0 } },
    ];
    const rollup = new Map([
      [
        "env-2:l2",
        {
          launcherKey: "env-2:l2",
          totalCards: 26,
          runningCards: 0,
          needsYouCards: 0,
          unreadCards: 0,
          liftRunningCards: 0,
          latestUpdatedAtMs: 1_000,
        },
      ],
    ]);
    expect(expandedGroupsNeedingInitialRead(markers, result.targets, rollup)).toEqual([]);
    expect(
      expandedGroupsNeedingInitialRead(markers, result.targets, rollup, new Map([["env-2:l2", 5]])).map(
        (entry) => entry.rowKey,
      ),
    ).toEqual(["env-2:l2"]);
  });
});
