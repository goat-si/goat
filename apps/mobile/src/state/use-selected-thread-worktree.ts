import { useMemo } from "react";

import { useSelectedThreadWorktreePath } from "./use-thread-detail";
import { useThreadSelection } from "./use-thread-selection";
import { isRemoteMachineThread } from "../features/fleet/threadMachine";
import { resolvePreferredThreadWorktreePath } from "../features/terminal/terminalLaunchContext";

// A remote machine's thread is reached through the paired host, so its worktree path names a folder on
// another machine. File, git and review panels address the paired host, so they get no cwd for it.
export function useSelectedThreadWorktree() {
  const { selectedThread, selectedThreadProject } = useThreadSelection();
  const detailWorktreePath = useSelectedThreadWorktreePath();
  const remote = selectedThread !== null && isRemoteMachineThread(selectedThread);

  const selectedThreadWorktreePath = useMemo(
    () =>
      remote
        ? null
        : resolvePreferredThreadWorktreePath({
            threadShellWorktreePath: selectedThread?.worktreePath ?? null,
            threadDetailWorktreePath: detailWorktreePath,
          }),
    [detailWorktreePath, remote, selectedThread?.worktreePath],
  );

  return {
    selectedThreadWorktreePath,
    selectedThreadCwd: remote
      ? null
      : (selectedThreadWorktreePath ?? selectedThreadProject?.workspaceRoot ?? null),
  };
}
