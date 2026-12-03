import { describe, expect, it } from "vitest";
import { FakeHost, blankCard } from "./fakeHost.ts";
import { pullRequestSearchContext } from "../composer/pullRequestSearchContext.ts";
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
import { resolveFavoriteEditorTarget } from "../ui-state/v1ShortcutsDispatch.ts";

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

  it("treats preparing or failed worktree cards as having no folder even if an older host sent root as effectiveCwd, and restores the worktree path once ready", () => {
    const base = blankCard("t-prep", "user", "prep", "2026-12-03T05:00:00Z", {
      botId: null,
      parent: null,
      model: "m",
      cwd: "/main-checkout",
    });
    const project = {
      id: "proj-1",
      title: "Repo",
      workspaceRoot: "/main-checkout",
      scripts: [],
      deletedAt: null,
    } as never;

    // 1. Preparing worktree (no worktreePath yet, older host erroneously sent effectiveCwd = root).
    const preparingWithStaleRoot = {
      ...base,
      projectId: "proj-1",
      effectiveCwd: "/main-checkout",
      workspace: {
        mode: "worktree" as const,
        root: "/main-checkout",
        worktreePath: null,
        branch: null,
        baseRef: "HEAD",
        managed: true,
        preparation: "preparing" as const,
      },
    };
    expect(isWorktreeCardNotReady(preparingWithStaleRoot)).toBe(true);
    expect(isLegacyWorktreeCard(preparingWithStaleRoot)).toBe(false);
    expect(worktreeNotReadyReason(preparingWithStaleRoot)).toBe(WORKTREE_PREPARING_REASON);
    expect(effectiveThreadCwd(preparingWithStaleRoot)).toBeNull();
    expect(effectiveWritableThreadCwd(preparingWithStaleRoot)).toEqual({
      cwd: null,
      disabledReason: WORKTREE_PREPARING_REASON,
    });
    // Shortcut open-in-editor must NOT fall back to project.workspaceRoot while preparing.
    expect(resolveFavoriteEditorTarget(preparingWithStaleRoot, [project])).toBeNull();

    // 2. Preparing existing-worktree adoption (worktreePath set, still preparing).
    const { effectiveCwd: _omitted, ...preparingWithoutEffectiveCwd } = preparingWithStaleRoot;
    const adoptingExisting = {
      ...preparingWithoutEffectiveCwd,
      workspace: {
        ...preparingWithStaleRoot.workspace,
        worktreePath: "/worktrees/existing",
      },
    };
    expect(effectiveThreadCwd(adoptingExisting)).toBeNull();
    expect(effectiveWritableThreadCwd(adoptingExisting)).toEqual({
      cwd: null,
      disabledReason: WORKTREE_PREPARING_REASON,
    });
    expect(resolveFavoriteEditorTarget(adoptingExisting, [project])).toBeNull();

    // 3. Failed worktree preparation.
    const failedWorktree = {
      ...preparingWithoutEffectiveCwd,
      workspace: {
        ...preparingWithStaleRoot.workspace,
        preparation: "failed" as const,
      },
    };
    expect(effectiveThreadCwd(failedWorktree)).toBeNull();
    expect(effectiveWritableThreadCwd(failedWorktree)).toEqual({
      cwd: null,
      disabledReason: WORKTREE_PREPARATION_FAILED_REASON,
    });
    expect(resolveFavoriteEditorTarget(failedWorktree, [project])).toBeNull();

    // 4. After preparation succeeds: both resolver and favorite-editor target use the worktree path.
    const readyWorktree = {
      ...preparingWithStaleRoot,
      effectiveCwd: "/worktrees/t-prep",
      workspace: {
        ...preparingWithStaleRoot.workspace,
        worktreePath: "/worktrees/t-prep",
        branch: "goat/12345678",
        preparation: "ready" as const,
      },
    };
    expect(isWorktreeCardNotReady(readyWorktree)).toBe(false);
    expect(effectiveThreadCwd(readyWorktree)).toBe("/worktrees/t-prep");
    expect(effectiveWritableThreadCwd(readyWorktree)).toEqual({
      cwd: "/worktrees/t-prep",
      disabledReason: null,
    });
    expect(resolveFavoriteEditorTarget(readyWorktree, [project])).toEqual({
      cwd: "/worktrees/t-prep",
      projectRoot: "/main-checkout",
    });

    // 5. Local (non-worktree) thread still carries the project root.
    const localThread = {
      ...base,
      projectId: "proj-1",
      effectiveCwd: "/main-checkout",
      workspace: {
        mode: "local" as const,
        root: "/main-checkout",
        worktreePath: null,
        branch: "main",
        baseRef: null,
        managed: false,
        preparation: null,
      },
    };
    expect(isWorktreeCardNotReady(localThread)).toBe(false);
    expect(effectiveThreadCwd(localThread)).toBe("/main-checkout");
    expect(effectiveWritableThreadCwd(localThread)).toEqual({
      cwd: "/main-checkout",
      disabledReason: null,
    });
    expect(resolveFavoriteEditorTarget(localThread, [project])).toEqual({
      cwd: "/main-checkout",
      projectRoot: "/main-checkout",
    });

    // 6. Composer # PR search context: existing not-ready worktree cards never fall back to new-thread draft cwd.
    expect(pullRequestSearchContext(preparingWithStaleRoot, "/draft-root").pullRequestCwd).toBeNull();
    expect(pullRequestSearchContext(adoptingExisting, "/draft-root").pullRequestCwd).toBeNull();
    expect(pullRequestSearchContext(failedWorktree, "/draft-root").pullRequestCwd).toBeNull();
    expect(pullRequestSearchContext(readyWorktree, "/draft-root").pullRequestCwd).toBe("/worktrees/t-prep");
    expect(pullRequestSearchContext(localThread, "/draft-root").pullRequestCwd).toBe("/main-checkout");
    expect(pullRequestSearchContext(null, "/draft-root").pullRequestCwd).toBe("/draft-root");
  });

  it("FakeHost refuses terminal_open with an explicit cwd while a worktree card is preparing", async () => {
    const { effectiveCwd: _omitted, ...prepBase } = blankCard("t-prep", "user", "prep", "2026-01-01T00:00:00Z", {
      botId: null,
      parent: null,
      model: "m",
      cwd: "/main-checkout",
    });
    const host = new FakeHost(
      {
        epoch: "ep-1",
        bots: [],
        threads: {
          "t-prep": {
            card: {
              ...prepBase,
              workspace: {
                mode: "worktree",
                root: "/main-checkout",
                worktreePath: null,
                branch: null,
                baseRef: "main",
                managed: true,
                preparation: "preparing",
              },
            },
            lines: [],
          },
        },
      },
      { connect: "open", latency: 0 },
    );
    await new Promise<void>((resolve) => {
      if (host.state === "open") {
        resolve();
        return;
      }
      const off = host.onState((state) => {
        if (state === "open") {
          off();
          resolve();
        }
      });
    });
    const reply = await new Promise<unknown>((resolve) => {
      const off = host.onFrame((frame) => {
        if (frame.type === "command_result" && frame.reqId === "term-1") {
          off();
          resolve(frame);
        }
      });
      host.send({
        type: "terminal_open",
        reqId: "term-1",
        clientRequestId: "term-1",
        threadId: "t-prep",
        cwd: "/main-checkout",
        cols: 80,
        rows: 24,
      });
    });
    expect(reply).toEqual(
      expect.objectContaining({
        type: "command_result",
        reqId: "term-1",
        ok: false,
        error: expect.objectContaining({
          reason: "not_available",
          message: WORKTREE_PREPARING_REASON,
        }),
      }),
    );
  });
});
