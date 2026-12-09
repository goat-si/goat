import { describe, expect, it } from "vitest";
import {
  availableScopes,
  defaultScope,
  HISTORY_CONTEXT_MESSAGES,
  HISTORY_HITS_PER_THREAD,
  historySearchInput,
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
});
