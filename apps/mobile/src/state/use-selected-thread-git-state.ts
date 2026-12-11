import { useMemo } from "react";

import { dedupeRemoteBranchesWithLocalMatches } from "@goat2/shared/git";

import { useBranches } from "./queries";
import { useEnvironmentQuery } from "./query";
import { sourceControlEnvironment } from "./sourceControl";
import { useVcsActionState } from "./use-vcs-action-state";
import { useThreadSelection } from "./use-thread-selection";
import { useSelectedThreadWorktree } from "./use-selected-thread-worktree";

export function useSelectedThreadGitState(options?: { readonly enabled?: boolean }) {
  const enabled = options?.enabled !== false;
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
    !enabled || selectedThread === null || selectedThread.id?.startsWith("goat2-remote:")
      ? null
      : sourceControlEnvironment.discovery({
          environmentId: selectedThread.environmentId,
          input: {},
        }),
  );

  const environmentId = selectedThread?.environmentId ?? null;
  const remoteThreadId = selectedThread?.id?.startsWith("goat2-remote:") ? selectedThread.id : null;
  const selectedThreadBranchTarget = useMemo(
    () => ({
      environmentId: enabled ? environmentId : null,
      cwd: enabled ? selectedThreadCwd : null,
      query: null,
      ...(remoteThreadId !== null ? { threadId: remoteThreadId } : {}),
    }),
    [enabled, environmentId, remoteThreadId, selectedThreadCwd],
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
