import { describe, expect, it } from "vitest";
import {
  availableScopes,
  defaultScope,
  HISTORY_CONTEXT_MESSAGES,
  HISTORY_HITS_PER_THREAD,
  historyFiltersActive,
  historyFiltersValid,
  historySearchInput,
  NO_HISTORY_FILTERS,
} from "./historySearch.ts";

const inThread = { threadId: "t1", projectId: "p1" };
const noProject = { threadId: "t1", projectId: null };
const nothing = { threadId: null, projectId: null };

describe("history search scope tabs (W4-1)", () => {
  it("offers thread and subtree only with a thread, project only with its project", () => {
    expect([...availableScopes(inThread)].sort()).toEqual(["all", "project", "subtree", "thread"]);
    expect([...availableScopes(noProject)].sort()).toEqual(["all", "subtree", "thread"]);
    expect([...availableScopes(nothing)]).toEqual(["all"]);
    expect(defaultScope(inThread)).toBe("thread");
    expect(defaultScope(nothing)).toBe("all");
  });

  it("sends each tab's search_threads fields", () => {
    expect(historySearchInput(" ae6a3d3 ", "thread", inThread)).toEqual({
      query: "ae6a3d3",
      scope: "thread",
      threadId: "t1",
      hitsPerThread: HISTORY_HITS_PER_THREAD,
      contextMessages: HISTORY_CONTEXT_MESSAGES,
      limit: 30,
    });
    expect(historySearchInput("결제", "subtree", inThread)).toMatchObject({ scope: "subtree", threadId: "t1" });
    expect(historySearchInput("deploy", "project", inThread)).toEqual({
      query: "deploy",
      scope: "project",
      projectIds: ["p1"],
      limit: 30,
    });
    expect(historySearchInput("deploy", "all", nothing)).toEqual({ query: "deploy", scope: "all", limit: 30 });
  });

  it("sends nothing for a one-character query or a tab the target cannot search", () => {
    expect(historySearchInput("a", "all", inThread)).toBeNull();
    expect(historySearchInput("deploy", "thread", nothing)).toBeNull();
    expect(historySearchInput("deploy", "project", noProject)).toBeNull();
  });

  it("adds the role and date filters to every tab", () => {
    const filters = { role: "assistant", since: "2026-12-01", until: "2026-12-09" } as const;
    expect(historySearchInput("deploy", "subtree", inThread, filters)).toEqual({
      query: "deploy",
      scope: "subtree",
      threadId: "t1",
      hitsPerThread: HISTORY_HITS_PER_THREAD,
      contextMessages: HISTORY_CONTEXT_MESSAGES,
      roles: ["assistant"],
      since: "2026-12-01",
      until: "2026-12-09",
      limit: 30,
    });
    expect(historySearchInput("deploy", "all", nothing, { ...NO_HISTORY_FILTERS, role: "user" })).toEqual({
      query: "deploy",
      scope: "all",
      roles: ["user"],
      limit: 30,
    });
    expect(historySearchInput("deploy", "project", inThread, { ...NO_HISTORY_FILTERS, until: "2026-12-09" })).toEqual({
      query: "deploy",
      scope: "project",
      projectIds: ["p1"],
      until: "2026-12-09",
      limit: 30,
    });
    // No filter: the request is the same as before.
    expect(historySearchInput("deploy", "all", nothing, NO_HISTORY_FILTERS)).toEqual({ query: "deploy", scope: "all", limit: 30 });
  });

  it("sends nothing while the dates are out of order, and one day is a valid range", () => {
    const backwards = { role: "any", since: "2026-12-09", until: "2026-12-01" } as const;
    expect(historyFiltersValid(backwards)).toBe(false);
    expect(historySearchInput("deploy", "all", nothing, backwards)).toBeNull();
    expect(historyFiltersValid({ role: "any", since: "2026-12-09", until: "2026-12-09" })).toBe(true);
    expect(historyFiltersValid({ role: "any", since: "yesterday", until: "" })).toBe(false);
    expect(historyFiltersActive(NO_HISTORY_FILTERS)).toBe(false);
    expect(historyFiltersActive({ ...NO_HISTORY_FILTERS, since: "2026-12-01" })).toBe(true);
  });
});
