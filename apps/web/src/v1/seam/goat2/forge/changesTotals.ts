// GOAT 2 seam (lane goat2_right_panel_git_pr S1): the details card's Changes row totals.
// resolveChangesTotals adapts GOAT 1 apps/web/src/components/GitActionsControl.logic.ts:540-600 and useChangesTotals
// adapts apps/web/src/components/useChangesTotals.ts:15-74 @ 916b5ccc1b2. v1 read the Diff panel's branch-range preview
// (one cached query); GOAT 2 asks the host's `vcs_diff` branch scope with the same base and whitespace choice the
// Changes tab uses, so the row and the tab compare the same thing. GOAT 2's git status has no `branchChanges`, so the
// fallback is the working tree only.
import type { PullRequestChangeBreakdown } from "@goat/contracts";
import { summarizeChangedFiles } from "@goat/shared/changedFileKind";
import type { GitStatusResult } from "@goat2/contracts-rs";
import { useEffect, useState } from "react";
import type { HostClient } from "../../../../host/client.ts";
import type { DiffList } from "../../../../host/wire.ts";
import { selectThreadBranchBaseRef, useDiffPanelSessionStore, useDiffPanelStore } from "../../../diffPanelStore";
import { useClientSettings } from "../../hooks/useSettings";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";

const UNREADABLE = { state: "unavailable", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [] } as unknown as DiffList;

export type ChangesLineTotals = {
  readonly insertions: number;
  readonly deletions: number;
  /** Ref the counts compare against; `null` means they are uncommitted changes against HEAD. */
  readonly baseRef: string | null;
  readonly breakdown?: PullRequestChangeBreakdown;
};

/** v1 resolveChangesTotals: a branch comparison the host could read wins (an empty one reads +0 -0 against its base, as
 * v1's preview with no files), otherwise the working tree against HEAD. */
export function resolveChangesTotals(
  status: GitStatusResult | null | undefined,
  branch: DiffList | null | undefined,
  includeBreakdown = false,
): ChangesLineTotals | null {
  if (branch && branch.state === "ready") {
    let insertions = 0;
    let deletions = 0;
    for (const file of branch.files) {
      insertions += file.additions;
      deletions += file.deletions;
    }
    return {
      insertions,
      deletions,
      baseRef: branch.baseRef ?? null,
      ...(includeBreakdown
        ? { breakdown: summarizeChangedFiles(branch.files.map((file) => ({ path: file.path, additions: file.additions, deletions: file.deletions }))) }
        : {}),
    };
  }
  if (!status) return null;
  const tree = status.workingTree;
  let breakdown: PullRequestChangeBreakdown = null;
  if (includeBreakdown) {
    const files = tree.files.map((file) => ({ path: file.path, additions: file.insertions, deletions: file.deletions }));
    const fileInsertions = files.reduce((sum, file) => sum + file.additions, 0);
    const fileDeletions = files.reduce((sum, file) => sum + file.deletions, 0);
    if (fileInsertions === tree.insertions && fileDeletions === tree.deletions) breakdown = summarizeChangedFiles(files);
  }
  return {
    insertions: tree.insertions,
    deletions: tree.deletions,
    baseRef: null,
    ...(includeBreakdown ? { breakdown } : {}),
  };
}

/** v1 useChangesTotals: reads the branch comparison again whenever the status or a workspace mutation moves. */
export function useChangesTotals(input: {
  readonly client: HostClient | null;
  readonly threadId: string | null;
  readonly gitStatus: GitStatusResult | null;
  readonly isPanel: boolean;
  /** Advances when the folder may have changed (runs, workspace mutations, git actions), as the Changes tab's revision. */
  readonly revision: string;
}): ChangesLineTotals {
  const baseRef = useDiffPanelStore((state) =>
    input.threadId ? selectThreadBranchBaseRef(state, scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(input.threadId))) : null,
  );
  const setting = useClientSettings((settings) => settings.diffIgnoreWhitespace);
  const ignoreWhitespace = useDiffPanelSessionStore((state) => state.ignoreWhitespace) ?? setting;
  const status = input.gitStatus;
  const key = input.isPanel && input.client && input.threadId && status?.isRepo
    ? JSON.stringify([input.threadId, baseRef, ignoreWhitespace, input.revision, status.refName,
        status.workingTree.insertions, status.workingTree.deletions, status.aheadOfDefaultCount])
    : null;
  const [branch, setBranch] = useState<{ readonly key: string; readonly scope: string; readonly list: DiffList } | null>(null);
  // The comparison this read answers: a newer revision of the same thread and base keeps showing the last answer while
  // it reads (v1's revisioned query keeps its value while waiting); another thread, base or whitespace choice never does.
  const scope = JSON.stringify([input.threadId, baseRef, ignoreWhitespace]);
  const client = input.client;
  const threadId = input.threadId;
  // ratchet-allow react-effect-hooks -- one host read per status revision, as v1's revisioned branch-range query
  useEffect(() => {
    if (key === null || !client || !threadId || typeof client.vcsDiff !== "function") return;
    let live = true;
    void client
      .vcsDiff({ threadId, scope: "branch", ignoreWhitespace, ...(baseRef ? { baseRef } : {}) })
      .then((list) => {
        if (live) setBranch({ key, scope, list });
      }, () => {
        // A failed branch read keeps the working-tree totals, as v1 does without a preview.
        if (live) setBranch({ key, scope, list: { ...UNREADABLE, scope: "branch" } });
      });
    return () => {
      live = false;
    };
  }, [key, scope, client, threadId, baseRef, ignoreWhitespace]);
  return (
    resolveChangesTotals(status, key !== null && branch?.scope === scope ? branch.list : null, true) ?? { insertions: 0, deletions: 0, baseRef: null }
  );
}
