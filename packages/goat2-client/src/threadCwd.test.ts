// Effective and writable thread cwd rules: worktree cards fail closed, never falling back to the main checkout.
import { describe, expect, it } from "vitest";
import {
  EFFECTIVE_CWD_CAPABILITY,
  LEGACY_WORKTREE_UPDATE_REASON,
  WORKTREE_PREPARATION_FAILED_REASON,
  WORKTREE_PREPARING_REASON,
  effectiveThreadCwd,
  effectiveWritableThreadCwd,
  isLegacyWorktreeCard,
  isWorktreeCardNotReady,
  worktreeNotReadyReason,
} from "./threadCwd.ts";

const local = { engine: { cwd: "/repo" } };
const project = { engine: { cwd: "/repo" }, workspace: { mode: "local", root: " /root " } };
const ready = { engine: { cwd: "/repo" }, workspace: { mode: "worktree", root: "/repo", worktreePath: "/wt", preparation: "ready" } };
const hosted = { ...ready, effectiveCwd: "/host-wt" };
const preparing = { engine: { cwd: "/repo" }, effectiveCwd: "/repo", workspace: { mode: "worktree", root: "/repo", preparation: "preparing" } };
const failed = { ...preparing, workspace: { ...preparing.workspace, preparation: "failed" } };
const pathless = { engine: { cwd: "/repo" }, workspace: { mode: "worktree", root: "/repo", worktreePath: "  " } };

describe("effectiveThreadCwd", () => {
  it("uses the host's effectiveCwd, then the worktree, then the root or engine cwd", () => {
    expect(effectiveThreadCwd(null)).toBeNull();
    expect(effectiveThreadCwd(undefined)).toBeNull();
    expect(effectiveThreadCwd(local)).toBe("/repo");
    expect(effectiveThreadCwd(project)).toBe("/root");
    expect(effectiveThreadCwd({ engine: { cwd: "/repo" }, workspace: { root: "  " } })).toBe("/repo");
    expect(effectiveThreadCwd(hosted)).toBe("/host-wt");
    expect(effectiveThreadCwd(ready)).toBe("/wt");
    expect(effectiveThreadCwd({ ...local, effectiveCwd: " /e " })).toBe("/e");
  });

  it("never falls back to the main checkout for a worktree card", () => {
    expect(effectiveThreadCwd(preparing)).toBeNull();
    expect(effectiveThreadCwd(failed)).toBeNull();
    expect(effectiveThreadCwd(pathless)).toBeNull();
  });
});

describe("worktree readiness", () => {
  it("names why a worktree card has no folder yet", () => {
    expect(isWorktreeCardNotReady(project)).toBe(false);
    expect(isWorktreeCardNotReady(ready)).toBe(false);
    expect(isWorktreeCardNotReady(preparing)).toBe(true);
    expect(isWorktreeCardNotReady(pathless)).toBe(true);
    expect(worktreeNotReadyReason(null)).toBeNull();
    expect(worktreeNotReadyReason(ready)).toBeNull();
    expect(worktreeNotReadyReason(preparing)).toBe(WORKTREE_PREPARING_REASON);
    expect(worktreeNotReadyReason(failed)).toBe(WORKTREE_PREPARATION_FAILED_REASON);
    expect(worktreeNotReadyReason(pathless)).toBe(WORKTREE_PREPARING_REASON);
  });

  it("flags legacy worktree cards unless the host resolves the cwd or advertises the capability", () => {
    expect(isLegacyWorktreeCard(null)).toBe(false);
    expect(isLegacyWorktreeCard(local)).toBe(false);
    expect(isLegacyWorktreeCard(ready)).toBe(true);
    expect(isLegacyWorktreeCard({ engine: { cwd: "/repo" }, workspace: { worktreePath: "/wt" } })).toBe(true);
    expect(isLegacyWorktreeCard(hosted)).toBe(false);
    expect(isLegacyWorktreeCard(ready, [EFFECTIVE_CWD_CAPABILITY])).toBe(false);
    expect(isLegacyWorktreeCard(ready, ["other/1"])).toBe(true);
    expect(isLegacyWorktreeCard(preparing)).toBe(false);
    expect(isLegacyWorktreeCard(failed)).toBe(false);
  });
});

describe("effectiveWritableThreadCwd", () => {
  it("refuses with the user-visible reason while a worktree is not usable", () => {
    expect(effectiveWritableThreadCwd(null)).toEqual({ cwd: null, disabledReason: null });
    expect(effectiveWritableThreadCwd(preparing)).toEqual({ cwd: null, disabledReason: WORKTREE_PREPARING_REASON });
    expect(effectiveWritableThreadCwd(failed)).toEqual({ cwd: null, disabledReason: WORKTREE_PREPARATION_FAILED_REASON });
    expect(effectiveWritableThreadCwd(ready)).toEqual({ cwd: null, disabledReason: LEGACY_WORKTREE_UPDATE_REASON });
    expect(effectiveWritableThreadCwd(pathless, [EFFECTIVE_CWD_CAPABILITY])).toEqual({
      cwd: null,
      disabledReason: WORKTREE_PREPARING_REASON,
    });
  });

  it("returns the effective cwd when writes are safe", () => {
    expect(effectiveWritableThreadCwd(local)).toEqual({ cwd: "/repo", disabledReason: null });
    expect(effectiveWritableThreadCwd(hosted)).toEqual({ cwd: "/host-wt", disabledReason: null });
    expect(effectiveWritableThreadCwd(ready, [EFFECTIVE_CWD_CAPABILITY])).toEqual({ cwd: "/wt", disabledReason: null });
  });
});
