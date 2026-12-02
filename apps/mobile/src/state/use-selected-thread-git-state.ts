import { useMemo } from "react";

import { dedupeRemoteBranchesWithLocalMatches } from "@goat/shared/git";

import { useBranches } from "./queries";
import { useEnvironmentQuery } from "./query";
import { sourceControlEnvironment } from "./sourceControl";
import { useVcsActionState } from "./use-vcs-action-state";
import { useThreadSelection } from "./use-thread-selection";
import { useSelectedThreadWorktree } from "./use-selected-thread-worktree";

export interface SelectedThreadGitStateOptions {
  readonly enabled?: boolean;
}

export function useSelectedThreadGitState(options?: SelectedThreadGitStateOptions) {
  const enabled = options?.enabled ?? true;
  const { selectedThread } = useThreadSelection();
  const { selectedThreadCwd } = useSelectedThreadWorktree();

  const selectedThreadGitTarget = useMemo(
    () => ({
      environmentId: selectedThread?.environmentId ?? null,
      cwd: selectedThreadCwd,
    }),
    [selectedThread?.environmentId, selectedThreadCwd],
  );
  const gitActionState = useVcsActionState(selectedThreadGitTarget);
  const sourceControlDiscovery = useEnvironmentQuery(
    enabled && selectedThread !== null
      ? sourceControlEnvironment.discovery({
          environmentId: selectedThread.environmentId,
          input: {},
        })
      : null,
  );

  const selectedThreadBranchTarget = useMemo(
    () => ({
      environmentId: enabled ? (selectedThread?.environmentId ?? null) : null,
      cwd: enabled ? selectedThreadCwd : null,
      query: null,
    }),
    [enabled, selectedThread?.environmentId, selectedThreadCwd],
  );
  const selectedThreadBranchState = useBranches(selectedThreadBranchTarget);
  const selectedThreadBranches = useMemo(
    () =>
      dedupeRemoteBranchesWithLocalMatches(selectedThreadBranchState.data?.refs ?? []).filter(
        (branch) => !branch.isRemote,
      ),
    [selectedThreadBranchState.data?.refs],
  );

  return {
    gitOperationLabel: gitActionState.currentLabel,
    sourceControlDiscovery,
    selectedThreadBranches,
  };
}
