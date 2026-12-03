/** Fence a skip to the preparation refusal the user saw. */
export function setupSkipCommand(threadId: string, expectedRunId: string) {
  return { type: "retry_thread" as const, threadId, skipSetup: true, expectedRunId };
}
