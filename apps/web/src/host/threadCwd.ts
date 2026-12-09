// Thin re-export over `@goat2/client` threadCwd (effective and writable thread cwd rules live there).
export {
  EFFECTIVE_CWD_CAPABILITY,
  LEGACY_WORKTREE_UPDATE_REASON,
  WORKTREE_PREPARATION_FAILED_REASON,
  WORKTREE_PREPARING_REASON,
  effectiveThreadCwd,
  effectiveWritableThreadCwd,
  isLegacyWorktreeCard,
  isWorktreeCardNotReady,
  worktreeNotReadyReason,
} from "@goat2/client";
