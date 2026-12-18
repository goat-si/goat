import { describe, expect, it } from "vite-plus/test";
import { ProjectCardPager } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";

import { launchHeldSources, launchPagesByRowKey, opensWithLaunchRead } from "./launchPages";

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
});
