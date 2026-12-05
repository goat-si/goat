import type { GitStatusResult } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import type { DiffList } from "../../../../host/wire.ts";
import { resolveChangesTotals } from "./changesTotals.ts";

function makeStatus(overrides: Partial<GitStatusResult> = {}): GitStatusResult {
  return {
    isRepo: true,
    hasPrimaryRemote: true,
    isDefaultRef: false,
    refName: "feat/live-refresh",
    hasUpstream: false,
    aheadCount: 1,
    behindCount: 0,
    aheadOfDefaultCount: 1,
    hasWorkingTreeChanges: false,
    workingTree: { files: [], insertions: 0, deletions: 0 },
    pr: null,
    ...overrides,
  };
}

describe("resolveChangesTotals (v1 GitActionsControl.logic.ts:552-600 parity)", () => {
  it("prefers a ready vcs_diff branch comparison over status.branchChanges and workingTree", () => {
    const status = makeStatus({
      branchChanges: { baseRef: "origin/main", insertions: 10, deletions: 2 },
      workingTree: { files: [{ path: "a.ts", insertions: 3, deletions: 1 }], insertions: 3, deletions: 1 },
    });
    const branch = {
      state: "ready",
      baseRef: "origin/develop",
      files: [{ path: "b.ts", additions: 7, deletions: 4 }],
      totals: { count: 1, additions: 7, deletions: 4 },
      turns: [],
    } as unknown as DiffList;

    expect(resolveChangesTotals(status, branch)).toEqual({
      insertions: 7,
      deletions: 4,
      baseRef: "origin/develop",
    });
  });

  it("uses non-zero status.branchChanges when vcs_diff branch comparison is absent or loading", () => {
    const status = makeStatus({
      branchChanges: { baseRef: "origin/main", insertions: 12, deletions: 3 },
      workingTree: { files: [], insertions: 0, deletions: 0 },
    });

    expect(resolveChangesTotals(status, null, true)).toEqual({
      insertions: 12,
      deletions: 3,
      baseRef: "origin/main",
      breakdown: null,
    });
  });

  it("prefers non-zero workingTree over zero branchChanges so dirty files are never hidden by +0 -0", () => {
    const status = makeStatus({
      hasWorkingTreeChanges: true,
      branchChanges: { baseRef: "origin/main", insertions: 0, deletions: 0 },
      workingTree: {
        files: [{ path: "src/app.ts", insertions: 5, deletions: 2 }],
        insertions: 5,
        deletions: 2,
      },
    });

    const totals = resolveChangesTotals(status, null, true);
    expect(totals).toMatchObject({
      insertions: 5,
      deletions: 2,
      baseRef: null,
    });
    expect(totals?.breakdown).not.toBeNull();
  });

  it("preserves branchChanges.baseRef when both branchChanges and workingTree are zero", () => {
    const status = makeStatus({
      branchChanges: { baseRef: "origin/main", insertions: 0, deletions: 0 },
      workingTree: { files: [], insertions: 0, deletions: 0 },
    });

    expect(resolveChangesTotals(status, null)).toEqual({
      insertions: 0,
      deletions: 0,
      baseRef: "origin/main",
    });
  });
});
