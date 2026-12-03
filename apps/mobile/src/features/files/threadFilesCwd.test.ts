import { expect, it } from "vite-plus/test";

import { resolveThreadFilesCwd } from "./threadFilesCwd";

it("lists only the thread's own folder and never substitutes the project root", () => {
  expect(
    resolveThreadFilesCwd({
      routeCwd: null,
      routeProjectRoot: null,
      threadId: "thread-1",
      selectedThreadCwd: null,
    }),
  ).toBeNull();
  expect(
    resolveThreadFilesCwd({
      routeCwd: null,
      routeProjectRoot: null,
      threadId: "thread-1",
      selectedThreadCwd: "/repo/.worktrees/t1",
    }),
  ).toBe("/repo/.worktrees/t1");
});

it("keeps a folder or project named by the route", () => {
  expect(
    resolveThreadFilesCwd({ routeCwd: "/named", routeProjectRoot: "/repo", threadId: null, selectedThreadCwd: null }),
  ).toBe("/named");
  expect(
    resolveThreadFilesCwd({ routeCwd: null, routeProjectRoot: "/repo", threadId: null, selectedThreadCwd: null }),
  ).toBe("/repo");
});
