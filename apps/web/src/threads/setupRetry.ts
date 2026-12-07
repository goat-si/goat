/** Fence a skip to the preparation refusal the user saw. */
export function setupSkipCommand(threadId: string, expectedRunId: string) {
  return { type: "retry_thread" as const, threadId, skipSetup: true, expectedRunId };
}

/** Approve exactly the setup script or Git hook digest the user saw on that refusal, then retry it. */
export function setupApproveCommand(threadId: string, expectedRunId: string, expectedDigest: string) {
  return { type: "approve_worktree_script" as const, threadId, expectedRunId, expectedDigest };
}
