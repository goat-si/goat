import { expect, it } from "vite-plus/test";

import { threadWorkspaceCwd } from "./threadWorkspaceCwd";

it("never gives an existing thread the project root when its own folder is unknown", () => {
  expect(threadWorkspaceCwd({ threadCwd: null, projectWorkspaceRoot: "/repo", isDraft: false })).toBeNull();
  expect(threadWorkspaceCwd({ threadCwd: "/repo/wt", projectWorkspaceRoot: "/repo", isDraft: false })).toBe("/repo/wt");
});

it("lets a new task's draft use its chosen folder or the project root", () => {
  expect(threadWorkspaceCwd({ threadCwd: null, projectWorkspaceRoot: "/repo", isDraft: true })).toBe("/repo");
  expect(threadWorkspaceCwd({ threadCwd: "/picked", projectWorkspaceRoot: "/repo", isDraft: true })).toBe("/picked");
});
