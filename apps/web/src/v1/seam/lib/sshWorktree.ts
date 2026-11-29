// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): v1 lib/sshWorktree.ts @916b5ccc1b2 (saved SSH connections as
// worktree destinations). GOAT 2 has no SSH connections (Part 2 machines lane), so no option is ever offered; the type and
// the lookup the lifted BranchToolbar uses are v1's (sshWorktree.ts:7-12, :56-68, the lookup verbatim).
import type { DraftSshDestination } from "../composerDraftStore";

export interface SavedSshWorktreeOption {
  destination: DraftSshDestination;
  /** v1: an SshConnectionProfile; GOAT 2 has none. */
  profile: never;
  label: string;
  disabledReason: string | null;
}
export function findSavedSshWorktreeOption(
  options: ReadonlyArray<SavedSshWorktreeOption>,
  destination: DraftSshDestination | null | undefined,
): SavedSshWorktreeOption | null {
  if (!destination) return null;
  return (
    options.find(
      ({ destination: candidate }) =>
        candidate.connectionId === destination.connectionId &&
        candidate.environmentId === destination.environmentId,
    ) ?? null
  );
}
