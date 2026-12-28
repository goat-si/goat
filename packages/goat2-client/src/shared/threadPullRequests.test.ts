import { describe, expect, it } from "vitest";
import { visibleThreadPullRequests } from "./threadPullRequests.ts";

const link = (number: number, source: string) => ({ number, source });

describe("visibleThreadPullRequests", () => {
  it("drops dismissed stack members and keeps the rest in order", () => {
    const links = [link(1, "manual"), link(2, "stack-dismissed"), link(3, "stack"), link(4, "stack-dismissed")];
    expect(visibleThreadPullRequests(links).map((entry) => entry.number)).toEqual([1, 3]);
    expect(visibleThreadPullRequests([])).toEqual([]);
  });

  it("keeps every other source", () => {
    for (const source of ["manual", "stack", "branch", "agent", ""]) {
      expect(visibleThreadPullRequests([link(1, source), link(2, "stack-dismissed")]), source).toEqual([link(1, source)]);
    }
  });
});
