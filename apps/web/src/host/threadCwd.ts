export const EFFECTIVE_CWD_CAPABILITY = "effective_cwd/1";

export const LEGACY_WORKTREE_UPDATE_REASON =
  "The machine running this thread needs an update before worktree file actions can run.";

export const WORKTREE_PREPARING_REASON =
  "The worktree for this thread is still being prepared.";

export const WORKTREE_PREPARATION_FAILED_REASON =
  "Worktree preparation failed for this thread.";

type CardWorkspace = {
  readonly mode?: string | null | undefined;
  readonly root?: string | null | undefined;
  readonly worktreePath?: string | null | undefined;
  readonly preparation?: string | null | undefined;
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
 * True when a worktree-mode card does not yet have a ready worktree folder (preparing, failed,
 * or missing `worktreePath`). Consumers must treat it as having no folder rather than acting on
 * `workspace.root` or `engine.cwd`.
 */
export function isWorktreeCardNotReady(card: CardCwd | null | undefined): boolean {
  if (!card?.workspace || card.workspace.mode !== "worktree") return false;
  if (card.workspace.preparation === "preparing" || card.workspace.preparation === "failed") {
    return true;
  }
  return !nonEmpty(card.workspace.worktreePath);
}

/** User-visible reason when a worktree-mode card has no ready folder yet. */
export function worktreeNotReadyReason(card: CardCwd | null | undefined): string | null {
  if (!card?.workspace || card.workspace.mode !== "worktree") return null;
  if (card.workspace.preparation === "preparing") return WORKTREE_PREPARING_REASON;
  if (card.workspace.preparation === "failed") return WORKTREE_PREPARATION_FAILED_REASON;
  if (!nonEmpty(card.workspace.worktreePath)) return WORKTREE_PREPARING_REASON;
  return null;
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
  if (
    card.workspace?.mode === "worktree" &&
    (card.workspace.preparation === "preparing" || card.workspace.preparation === "failed")
  ) {
    return false;
  }
  if (nonEmpty(card.effectiveCwd)) return false;
  if (!hasWorktreeWorkspace(card)) return false;
  if (hostCapabilities?.includes(EFFECTIVE_CWD_CAPABILITY)) return false;
  return true;
}

/**
 * Execution directory supplied by current hosts, with fail-closed worktree rules:
 * - A worktree-mode card whose worktree is not ready (preparing, failed, or no `worktreePath`)
 *   always resolves to `null`, even if an older host sent `workspace.root` as `effectiveCwd`.
 * - Otherwise uses host-owned `effectiveCwd` when present.
 * - When absent and the card records a worktree, uses `workspace.worktreePath` (or `null` if
 *   unset) and NEVER falls back to `engine.cwd` or `workspace.root`.
 * - Falls back to `workspace.root` / `engine.cwd` only when the card has no worktree at all.
 */
export function effectiveThreadCwd(card: CardCwd | null | undefined): string | null {
  if (!card) return null;
  if (isWorktreeCardNotReady(card)) return null;
  const hostResolved = nonEmpty(card.effectiveCwd);
  if (hostResolved) return hostResolved;
  const worktreePath = nonEmpty(card.workspace?.worktreePath);
  if (worktreePath) return worktreePath;
  if (card.workspace?.mode === "worktree") return null;
  return nonEmpty(card.workspace?.root) ?? nonEmpty(card.engine.cwd);
}

/**
 * Writable execution directory for mutating actions (Git actions, file saves, terminal start,
 * project scripts, rollback). Refuses (`cwd: null`) while a worktree is preparing/failed or on
 * legacy worktree cards lacking host `effectiveCwd`, returning the user-visible reason.
 */
export function effectiveWritableThreadCwd(
  card: CardCwd | null | undefined,
  hostCapabilities?: readonly string[] | null,
): { readonly cwd: string | null; readonly disabledReason: string | null } {
  if (!card) return { cwd: null, disabledReason: null };
  if (card.workspace?.mode === "worktree" && card.workspace.preparation === "preparing") {
    return { cwd: null, disabledReason: WORKTREE_PREPARING_REASON };
  }
  if (card.workspace?.mode === "worktree" && card.workspace.preparation === "failed") {
    return { cwd: null, disabledReason: WORKTREE_PREPARATION_FAILED_REASON };
  }
  if (isLegacyWorktreeCard(card, hostCapabilities)) {
    return { cwd: null, disabledReason: LEGACY_WORKTREE_UPDATE_REASON };
  }
  const notReadyReason = worktreeNotReadyReason(card);
  if (notReadyReason) {
    return { cwd: null, disabledReason: notReadyReason };
  }
  return { cwd: effectiveThreadCwd(card), disabledReason: null };
}
