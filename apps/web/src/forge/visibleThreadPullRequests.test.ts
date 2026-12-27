// visibleThreadPullRequests.ts: dismissed stack members are dropped, every other source is kept in order, and the
// result matches GOAT 1's packages/shared/src/threadPullRequests.ts for every source mix.
import type { ThreadPullRequestLink } from "@goat2/contracts";
import { visibleThreadPullRequests as v1VisibleThreadPullRequests } from "@goat2/client/thread-pull-requests";
import { describe, expect, it } from "vitest";
import { visibleThreadPullRequests } from "./visibleThreadPullRequests";

const SOURCES = ["manual", "stack", "stack-dismissed", "branch", "unknown"] as const;

function link(number: number, source: string): ThreadPullRequestLink {
  return { number, source, url: "https://github.com/o/r/pull/" + number, repository: "o/r", linkedAt: "2026-12-10T00:00:00.000Z" } as unknown as ThreadPullRequestLink;
}

describe("visibleThreadPullRequests", () => {
  it("drops dismissed stack members and keeps the rest in order", () => {
    const links = [link(1, "manual"), link(2, "stack-dismissed"), link(3, "stack"), link(4, "stack-dismissed")];
    expect(visibleThreadPullRequests(links).map((entry) => entry.number)).toEqual([1, 3]);
    expect(visibleThreadPullRequests([])).toEqual([]);
  });

  it("matches GOAT 1 for every mix of up to four sources", () => {
    let compared = 0;
    const visit = (prefix: ThreadPullRequestLink[]) => {
      expect(visibleThreadPullRequests(prefix)).toEqual(v1VisibleThreadPullRequests(prefix));
      compared++;
      if (prefix.length === 4) return;
      for (const source of SOURCES) visit([...prefix, link(prefix.length + 1, source)]);
    };
    visit([]);
    expect(compared).toBe(1 + 5 + 25 + 125 + 625);
  });
});
