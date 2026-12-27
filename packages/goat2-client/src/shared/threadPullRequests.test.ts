import { describe, expect, it } from "vitest";
import { visibleThreadPullRequests } from "./threadPullRequests.ts";

const link = (number: number, source: string) => ({ number, source });

describe("visibleThreadPullRequests", () => {
  it("drops dismissed stack members and keeps the rest in order", () => {
    const links = [link(1, "manual"), link(2, "stack-dismissed"), link(3, "stack"), link(4, "stack-dismissed")];
    expect(visibleThreadPullRequests(links).map((entry) => entry.number)).toEqual([1, 3]);
    expect(visibleThreadPullRequests([])).toEqual([]);
  });
});
