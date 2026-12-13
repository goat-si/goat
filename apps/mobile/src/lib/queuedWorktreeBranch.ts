import { buildTemporaryWorktreeBranchName } from "@goat2/shared/git";

/**
 * The temporary worktree branch a queued new-worktree task asks its machine for, derived from the task's command id.
 * Every resend of the task (a lost launch reply, a retry after the app relaunched) repeats the host command under the
 * same clientRequestId, and the host replays a repeat only when its arguments are the same: a fresh random branch on
 * each attempt was refused with idempotency_conflict although the first attempt had created the thread. A task with a
 * new command id (a conflict resend) gets a new branch.
 */
export function queuedWorktreeBranchName(commandId: string): string {
  return buildTemporaryWorktreeBranchName((byteLength) => stableHex(commandId, byteLength));
}

/** `byteLength` bytes of lowercase hex from FNV-1a (32-bit) over the seed and a block counter: same seed, same hex. */
export function stableHex(seed: string, byteLength: number): string {
  const parts: string[] = [];
  const targetLen = byteLength * 2;
  for (let block = 0; parts.length * 8 < targetLen; block++) {
    const text = block === 0 ? seed : seed + "#" + block;
    let hash = 0x811c9dc5;
    for (let index = 0; index < text.length; index++) {
      hash ^= text.charCodeAt(index);
      hash = Math.imul(hash, 0x01000193);
    }
    parts.push((hash >>> 0).toString(16).padStart(8, "0"));
  }
  return parts.join("").slice(0, targetLen);
}
