/**
 * The folder composer path search and workspace skills read for a thread screen. A new task's
 * draft has no thread folder yet, so it reads its chosen folder or the project root. An existing
 * thread reads only its own folder (useSelectedThreadWorktree): null while a worktree is still
 * being prepared or for a remote thread, never the project's main checkout.
 */
export function threadWorkspaceCwd(input: {
  readonly threadCwd: string | null | undefined;
  readonly projectWorkspaceRoot: string | null | undefined;
  readonly isDraft: boolean;
}): string | null {
  if (input.isDraft) return input.threadCwd ?? input.projectWorkspaceRoot ?? null;
  return input.threadCwd ?? null;
}
