/** Fence a skip to the preparation refusal the user saw. */
export function setupSkipCommand(threadId: string, expectedRunId: string) {
  return { type: "retry_thread" as const, threadId, skipSetup: true, expectedRunId };
}

/** Approve exactly the setup script or Git hook digest the user saw on that refusal, then retry it. */
export function setupApproveCommand(threadId: string, expectedRunId: string, expectedDigest: string) {
  return { type: "approve_worktree_script" as const, threadId, expectedRunId, expectedDigest };
}

/**
 * Whether this device offers Approve & Run on a thread's refusal: always for a thread of the connected host; for a
 * thread on another machine only when the connected host forwards it there (host_status remoteWorktreeScripts), where
 * that machine takes it from an owner-trusted peer only. Otherwise the card keeps its "open it on its host" guidance.
 */
export function setupApproveAvailable(
  thread: { readonly machine?: unknown },
  host: { readonly remoteLocked: boolean; readonly remoteWorktreeScripts: boolean },
): boolean {
  if (host.remoteLocked) return false;
  return !thread.machine || host.remoteWorktreeScripts;
}

/** Remote deletion also requires remoteDeleteArchive so the host can forward delete_thread to the owning machine. */
export function setupCancelAvailable(
  thread: { readonly machine?: unknown },
  host: { readonly canDelete: boolean; readonly remoteDeleteArchive: boolean },
): boolean {
  if (!host.canDelete) return false;
  return !thread.machine || host.remoteDeleteArchive;
}
