/**
 * What happens to an open edit when its run leaves the queue: an unchanged
 * edit just closes; a changed one moves into the thread's own draft when that
 * draft is empty, and is dropped otherwise so it never overwrites the user's
 * other work.
 */
export function resolveQueuedEditExit(input: {
  readonly editChanged: boolean;
  readonly threadDraftEmpty: boolean;
}): "kept" | "discarded" | "clean" {
  if (!input.editChanged) return "clean";
  return input.threadDraftEmpty ? "kept" : "discarded";
}

/** An open question owns the composer until its answer is submitted. */
export function queuedRunEditBlockedReason(input: {
  readonly openQuestionCount: number;
}): string | null {
  return input.openQuestionCount > 0 ? "Answer the question to edit queued messages" : null;
}
