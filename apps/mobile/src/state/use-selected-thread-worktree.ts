import { useMemo } from "react";

import { useSelectedThreadWorktreePath } from "./use-thread-detail";
import { useThreadSelection } from "./use-thread-selection";
import { isRemoteMachineThread } from "../features/fleet/threadMachine";
import { resolvePreferredThreadWorktreePath } from "../features/terminal/terminalLaunchContext";

// A remote machine's thread is reached through the paired host, so its worktree path names a folder on
// another machine. File, git and review panels address the paired host, so they get no cwd for it.
//
// A worktree thread's panels act on its worktree only, never on the project's main checkout (the
// desktop P0 fixed in e239d66e001; web rule in apps/web/src/host/threadCwd.ts). While a worktree is
// being prepared the host card has no worktree path and its effectiveCwd falls back to the project
// root, so for a worktree thread the cwd comes only from a known worktree path, and a cwd equal to
// the project root is refused. Cards without a workspace mode (older hosts) keep the old rule.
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

  const projectRoot = selectedThreadProject?.workspaceRoot ?? null;
  let selectedThreadCwd: string | null;
  if (remote || selectedThread === null) {
    selectedThreadCwd = null;
  } else if (selectedThread.source?.workspaceMode === "worktree") {
    const worktree = nonBlank(selectedThreadWorktreePath);
    const effective = nonBlank(selectedThread.source?.effectiveCwd);
    const candidate = worktree === null ? null : (effective ?? worktree);
    selectedThreadCwd =
      candidate !== null && !samePath(candidate, projectRoot) ? candidate : null;
  } else {
    selectedThreadCwd = selectedThreadWorktreePath ?? projectRoot;
  }

  return { selectedThreadWorktreePath, selectedThreadCwd };
}

function nonBlank(value: string | null | undefined): string | null {
  const trimmed = value?.trim();
  return trimmed ? trimmed : null;
}

function samePath(a: string, b: string | null): boolean {
  if (b === null) return false;
  const strip = (path: string) => path.trim().replace(/\/+$/, "");
  return strip(a) === strip(b);
}
