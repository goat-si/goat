// Optional metadata must leave room for the comments and the rest of the helper frame.
export const MAX_REVIEW_HUNK_BYTES = 8192;
export const MAX_REVIEW_HUNKS_JSON_BYTES = 128 * 1024;

/** Bound a cloned timeline; never remove a comment or hide a malformed non-string hunk. */
export function boundReviewHunks(value: unknown, budget = MAX_REVIEW_HUNKS_JSON_BYTES): void {
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  const timeline = value as Record<string, unknown>;
  for (const key of ["reviewThreads", "overviewThreads"]) {
    const threads = timeline[key];
    if (!Array.isArray(threads)) continue;
    for (const thread of threads) {
      if (!thread || typeof thread !== "object" || !Array.isArray(thread.comments)) continue;
      for (const comment of thread.comments) {
        if (!comment || typeof comment !== "object" || Array.isArray(comment) || typeof comment.diffHunk !== "string") continue;
        const tooLarge = Buffer.byteLength(comment.diffHunk, "utf8") > MAX_REVIEW_HUNK_BYTES;
        const size = tooLarge ? 0 : Buffer.byteLength(JSON.stringify(comment.diffHunk), "utf8") + 96;
        if (tooLarge || size > budget) {
          delete comment.diffHunk; delete comment.originalStartLine; delete comment.originalLine;
        } else budget -= size;
      }
    }
  }
}
