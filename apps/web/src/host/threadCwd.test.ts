import { describe, expect, it } from "vitest";
import { blankCard } from "./fakeHost.ts";
import {
  EFFECTIVE_CWD_CAPABILITY,
  LEGACY_WORKTREE_UPDATE_REASON,
  effectiveThreadCwd,
  effectiveWritableThreadCwd,
  isLegacyWorktreeCard,
} from "./threadCwd.ts";

describe("effectiveThreadCwd", () => {
  it("uses the host's effective cwd and falls back for older non-worktree cards", () => {
    const card = blankCard("t", "user", "test", "2026-01-01T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "/repo" });
    expect(card.effectiveCwd).toBe("/repo");
    const { effectiveCwd: _effectiveCwd, ...oldCard } = card;
    expect(effectiveThreadCwd(oldCard)).toBe("/repo");
    expect(effectiveWritableThreadCwd(oldCard)).toEqual({ cwd: "/repo", disabledReason: null });
    expect(isLegacyWorktreeCard(oldCard)).toBe(false);
    expect(effectiveThreadCwd({ ...card, effectiveCwd: "/worktree" })).toBe("/worktree");
    expect(effectiveThreadCwd({ ...card, effectiveCwd: "  /worktree  " })).toBe("/worktree");
    expect(effectiveThreadCwd({ ...card, effectiveCwd: "  " })).toBe("/repo");
    expect(effectiveThreadCwd({ ...oldCard, engine: { ...card.engine, cwd: "  " } })).toBeNull();
    expect(effectiveThreadCwd(undefined)).toBeNull();
  });

  it("never falls back to engine.cwd for an old-shape worktree card and disables writes until the host updates", () => {
    const base = blankCard("t-wt", "user", "worktree", "2026-01-01T00:00:00Z", {
      botId: null,
      parent: null,
      model: "m",
      cwd: "/main-checkout",
    });
    const { effectiveCwd: _effectiveCwd, ...withoutEffective } = base;
    const oldWorktreeCard = {
      ...withoutEffective,
      workspace: {
        mode: "worktree" as const,
        root: "/main-checkout",
        worktreePath: "/worktrees/t-wt",
        branch: "goat2/t-wt",
        baseRef: "main",
        managed: true,
        preparation: null,
      },
    };

    // Reads see the worktree path, NEVER engine.cwd (/main-checkout).
    expect(effectiveThreadCwd(oldWorktreeCard)).toBe("/worktrees/t-wt");
    // Writes fail closed with the update-required reason.
    expect(isLegacyWorktreeCard(oldWorktreeCard)).toBe(true);
    expect(effectiveWritableThreadCwd(oldWorktreeCard)).toEqual({
      cwd: null,
      disabledReason: LEGACY_WORKTREE_UPDATE_REASON,
    });

    // An old-shape worktree card with no worktreePath yet returns null, never /main-checkout.
    const preparingWorktreeCard = {
      ...oldWorktreeCard,
      workspace: { ...oldWorktreeCard.workspace, worktreePath: null },
    };
    expect(effectiveThreadCwd(preparingWorktreeCard)).toBeNull();
    expect(effectiveWritableThreadCwd(preparingWorktreeCard)).toEqual({
      cwd: null,
      disabledReason: LEGACY_WORKTREE_UPDATE_REASON,
    });

    // Advertising effective_cwd/1 distinguishes a current host from an older host.
    expect(isLegacyWorktreeCard(preparingWorktreeCard, [EFFECTIVE_CWD_CAPABILITY])).toBe(false);
    expect(isLegacyWorktreeCard(oldWorktreeCard, ["cards", "host_status"])).toBe(true);

    // Once the host supplies effectiveCwd, both reads and writes use it.
    const currentWorktreeCard = { ...oldWorktreeCard, effectiveCwd: "/worktrees/t-wt" };
    expect(isLegacyWorktreeCard(currentWorktreeCard)).toBe(false);
    expect(effectiveWritableThreadCwd(currentWorktreeCard)).toEqual({
      cwd: "/worktrees/t-wt",
      disabledReason: null,
    });
  });
});
