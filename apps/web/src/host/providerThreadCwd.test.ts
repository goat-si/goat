import { describe, expect, it } from "vitest";
import { effectiveThreadCwd } from "./threadCwd.ts";

describe("provider discovery cwd", () => {
  it("prefers the host-resolved cwd and never falls back to the main checkout for worktrees", () => {
    const card = { engine: { cwd: "/main" }, effectiveCwd: "/resolved", workspace: { mode: "worktree", root: "/main", worktreePath: "/older-worktree" } };
    expect(effectiveThreadCwd(card)).toBe("/resolved");
    expect(effectiveThreadCwd({ ...card, effectiveCwd: undefined })).toBe("/older-worktree");
    expect(effectiveThreadCwd({ ...card, effectiveCwd: undefined, workspace: { ...card.workspace, worktreePath: null } })).toBeNull();
    expect(effectiveThreadCwd({ engine: { cwd: "/main" } })).toBe("/main");
  });
});
