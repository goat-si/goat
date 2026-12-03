/**
 * The folder the Files screen lists. A route that names a folder or a project uses it; a thread's
 * route uses only the thread's own folder (from useSelectedThreadWorktree), and null shows the
 * unavailable state. A thread route never falls back to the project root: for a worktree thread
 * that is the project's main checkout, and for a remote thread it is a folder on the paired host.
 */
export function resolveThreadFilesCwd(input: {
  readonly routeCwd: string | null;
  readonly routeProjectRoot: string | null | undefined;
  readonly threadId: string | null;
  readonly selectedThreadCwd: string | null;
}): string | null {
  return (
    input.routeCwd ??
    input.routeProjectRoot ??
    (input.threadId !== null ? input.selectedThreadCwd : null) ??
    null
  );
}
