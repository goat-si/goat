import { describe, expect, it } from "vitest";
import type { GitStatusResult } from "@goat2/contracts-rs";
import {
  buildGitActionMenuItems,
  getGitMenuActionDisabledReason,
  requiresDefaultBranchConfirmation,
  resolveDefaultBranchActionDialogCopy,
  resolveFeatureBranchUnavailableReason,
  resolveGitQuickAction,
} from "./gitActions.logic.ts";

function status(overrides: Partial<GitStatusResult> = {}): GitStatusResult {
  return {
    isRepo: true,
    refName: "feat/s12",
    isDefaultRef: false,
    hasUpstream: true,
    hasPrimaryRemote: true,
    aheadCount: 0,
    behindCount: 0,
    aheadOfDefaultCount: 0,
    hasWorkingTreeChanges: false,
    workingTree: { files: [], insertions: 0, deletions: 0 },
    pr: null,
    ...overrides,
  };
}

describe("gitActions.logic (lifted from v1 GitActionsControl.logic.ts @ 916b5ccc1b2)", () => {
  it("builds Commit, Push, and Create PR menu items against @goat2/contracts-rs GitStatusResult", () => {
    const dirtyAhead = status({ hasWorkingTreeChanges: true, aheadCount: 2, aheadOfDefaultCount: 2 });
    const items = buildGitActionMenuItems(dirtyAhead, false, true);
    expect(items.map((item) => ({ id: item.id, label: item.label, disabled: item.disabled }))).toEqual([
      { id: "commit", label: "Commit", disabled: false },
      { id: "push", label: "Push", disabled: false },
      { id: "pr", label: "Create PR", disabled: false },
    ]);

    // Open PR hides Create PR (v1 GitActionsControl.logic.ts:175-177).
    const withOpenPr = buildGitActionMenuItems(
      status({
        hasWorkingTreeChanges: true,
        aheadCount: 1,
        aheadOfDefaultCount: 1,
        pr: {
          host: "github.com",
          repository: "goat-si/goat",
          number: 42,
          url: "https://github.com/goat-si/goat/pull/42",
          state: "open",
          title: "Open PR",
          headBranch: "feat/s12",
          baseBranch: "main",
          isDraft: false,
          updatedAt: null,
          syncedAt: "2026-12-01T00:00:00Z",
        },
      }),
      false,
      true,
    );
    expect(withOpenPr.map((item) => item.id)).toEqual(["commit", "push"]);

    // No primary remote offers Commit only.
    const noRemote = buildGitActionMenuItems(
      status({ hasWorkingTreeChanges: true, hasPrimaryRemote: false }),
      false,
      false,
    );
    expect(noRemote.map((item) => item.id)).toEqual(["commit"]);

    // GitLab host uses MR terminology.
    const gitlab = buildGitActionMenuItems(
      status({
        aheadCount: 1,
        aheadOfDefaultCount: 1,
        pr: {
          host: "gitlab.com",
          repository: "group/project",
          number: 9,
          url: "https://gitlab.com/group/project/-/merge_requests/9",
          state: "closed",
          title: "Closed MR",
          headBranch: "feat/s12",
          baseBranch: "main",
          isDraft: false,
          updatedAt: null,
          syncedAt: "2026-12-01T00:00:00Z",
        },
      }),
      false,
      true,
    );
    expect(gitlab.find((item) => item.id === "pr")?.label).toBe("Create MR");
  });

  it("resolves quick actions and keeps behind-upstream honestly disabled until Host Slice 2 git_pull", () => {
    expect(resolveGitQuickAction(status({ hasWorkingTreeChanges: true }), false, false, true)).toEqual({
      label: "Commit, push & PR",
      disabled: false,
      kind: "run_action",
      action: "commit_push_pr",
    });

    expect(resolveGitQuickAction(status({ hasWorkingTreeChanges: true }), false, true, true)).toEqual({
      label: "Commit & push",
      disabled: false,
      kind: "run_action",
      action: "commit_push",
    });

    expect(resolveGitQuickAction(status({ aheadCount: 2, aheadOfDefaultCount: 2 }), false, false, true)).toEqual({
      label: "Push & create PR",
      disabled: false,
      kind: "run_action",
      action: "create_pr",
    });

    expect(resolveGitQuickAction(status({ behindCount: 3 }), false, false, true)).toEqual({
      label: "Pull",
      disabled: true,
      kind: "show_hint",
      hint: "Branch is behind upstream. Pull or rebase in a terminal first.",
    });

    expect(resolveGitQuickAction(status({ behindCount: 3 }), false, false, true, true)).toEqual({
      label: "Pull",
      disabled: false,
      kind: "run_pull",
    });

    expect(resolveGitQuickAction(status({ aheadCount: 1, behindCount: 1 }), false, false, true)).toMatchObject({
      label: "Sync ref",
      disabled: true,
      kind: "show_hint",
    });

    expect(resolveGitQuickAction(status({ refName: null }), false, false, true)).toMatchObject({
      label: "Commit",
      disabled: true,
      kind: "show_hint",
    });

    expect(resolveGitQuickAction(status({ aheadOfDefaultCount: 2 }), false, false, true)).toEqual({
      label: "Create PR",
      disabled: false,
      kind: "run_action",
      action: "create_pr",
    });

    expect(resolveGitQuickAction(status(), false, false, true)).toEqual({
      label: "Commit",
      disabled: true,
      kind: "show_hint",
      hint: "Branch is up to date. No action needed.",
    });
  });

  it("provides exact disabled reasons for disabled menu items", () => {
    const clean = status();
    const items = buildGitActionMenuItems(clean, false, true);
    expect(getGitMenuActionDisabledReason({ item: items[0]!, gitStatus: clean, isBusy: false, hasPrimaryRemote: true }))
      .toBe("Worktree is clean. Make changes before committing.");
    expect(getGitMenuActionDisabledReason({ item: items[1]!, gitStatus: clean, isBusy: false, hasPrimaryRemote: true }))
      .toBe("No local commits to push.");
    expect(getGitMenuActionDisabledReason({ item: items[2]!, gitStatus: clean, isBusy: false, hasPrimaryRemote: true }))
      .toBe("No local commits to include in a pull request.");
  });

  it("checks default-branch confirmation and feature-branch creation eligibility", () => {
    expect(requiresDefaultBranchConfirmation("commit", true)).toBe(false);
    expect(requiresDefaultBranchConfirmation("push", true)).toBe(true);
    expect(requiresDefaultBranchConfirmation("commit_push_pr", true)).toBe(true);
    expect(requiresDefaultBranchConfirmation("push", false)).toBe(false);

    const copy = resolveDefaultBranchActionDialogCopy({
      action: "commit_push_pr",
      branchName: "main",
      includesCommit: true,
      host: "github.com",
    });
    expect(copy.title).toContain("Commit, push & create PR");
    expect(copy.description).toContain('"main"');

    expect(resolveFeatureBranchUnavailableReason({
      action: "push",
      branchName: "main",
      hasWorkingTreeChanges: true,
    })).toContain("doesn't commit");
    expect(resolveFeatureBranchUnavailableReason({
      action: "commit_push_pr",
      branchName: "main",
      hasWorkingTreeChanges: true,
    })).toBeNull();
  });
});
