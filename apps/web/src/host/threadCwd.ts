export const EFFECTIVE_CWD_CAPABILITY = "effective_cwd/1";

export const LEGACY_WORKTREE_UPDATE_REASON =
  "The machine running this thread needs an update before worktree file actions can run.";

type CardWorkspace = {
  readonly mode?: string | null | undefined;
  readonly root?: string | null | undefined;
  readonly worktreePath?: string | null | undefined;
};

type CardCwd = {
  readonly engine: { readonly cwd: string };
  readonly effectiveCwd?: string | undefined;
  readonly workspace?: CardWorkspace | null | undefined;
};

function nonEmpty(value: string | null | undefined): string | null {
  const trimmed = value?.trim();
  return trimmed && trimmed.length > 0 ? trimmed : null;
}

function hasWorktreeWorkspace(card: CardCwd): boolean {
  return Boolean(nonEmpty(card.workspace?.worktreePath)) || card.workspace?.mode === "worktree";
}

/**
 * True when a worktree card lacks host-owned `effectiveCwd` (an older mesh host or pre-migration
 * cache) so writers fail closed rather than targeting the main checkout on an older host.
 */
export function isLegacyWorktreeCard(
  card: CardCwd | null | undefined,
  hostCapabilities?: readonly string[] | null,
): boolean {
  if (!card) return false;
  if (nonEmpty(card.effectiveCwd)) return false;
  if (!hasWorktreeWorkspace(card)) return false;
  if (hostCapabilities?.includes(EFFECTIVE_CWD_CAPABILITY)) return false;
  return true;
}

/**
 * Execution directory supplied by current hosts, with fail-closed fallback for older cards:
 * - Uses host-owned `effectiveCwd` when present.
 * - When absent and the card records a worktree, uses `workspace.worktreePath` (or `null` if
 *   unset) and NEVER falls back to `engine.cwd` or `workspace.root`.
 * - Falls back to `workspace.root` / `engine.cwd` only when the card has no worktree at all.
 */
export function effectiveThreadCwd(card: CardCwd | null | undefined): string | null {
  if (!card) return null;
  const hostResolved = nonEmpty(card.effectiveCwd);
  if (hostResolved) return hostResolved;
  const worktreePath = nonEmpty(card.workspace?.worktreePath);
  if (worktreePath) return worktreePath;
  if (card.workspace?.mode === "worktree") return null;
  return nonEmpty(card.workspace?.root) ?? nonEmpty(card.engine.cwd);
}

/**
 * Writable execution directory for mutating actions (Git actions, file saves, terminal start,
 * project scripts, rollback). Refuses (`cwd: null`) on legacy worktree cards lacking host
 * `effectiveCwd`, returning the user-visible reason that the thread's host needs an update.
 */
export function effectiveWritableThreadCwd(
  card: CardCwd | null | undefined,
  hostCapabilities?: readonly string[] | null,
): { readonly cwd: string | null; readonly disabledReason: string | null } {
  if (!card) return { cwd: null, disabledReason: null };
  if (isLegacyWorktreeCard(card, hostCapabilities)) {
    return { cwd: null, disabledReason: LEGACY_WORKTREE_UPDATE_REASON };
  }
  return { cwd: effectiveThreadCwd(card), disabledReason: null };
}
