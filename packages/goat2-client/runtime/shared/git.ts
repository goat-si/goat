import type { VcsRef } from "@goat2/contracts";
import * as Arr from "effect/Array";
import * as Result from "effect/Result";
/** New temporary branches use GOAT names; readers also recognize older clients' prefixes. */
export const WORKTREE_BRANCH_PREFIX = "goat";
export function deriveLocalBranchNameFromRemoteRef(branchName: string): string {
  const firstSeparatorIndex = branchName.indexOf("/");
  if (firstSeparatorIndex <= 0 || firstSeparatorIndex === branchName.length - 1) {
    return branchName;
  }
  return branchName.slice(firstSeparatorIndex + 1);
}

// Replace only Git-rejected whitespace; nonbreaking spaces are valid ref characters.
export function sanitizeNewRefName(rawName: string): string {
  return rawName.trim().replace(/[ \t\n\r\f\v]+/g, "-");
}

export function dedupeRemoteBranchesWithLocalMatches(
  refs: ReadonlyArray<VcsRef>,
): ReadonlyArray<VcsRef> {
  const localBranchNames = new Set(
    Arr.filterMap(refs, (refName) =>
      refName.isRemote ? Result.failVoid : Result.succeed(refName.name),
    ),
  );

  return refs.filter((refName) => {
    if (!refName.isRemote || refName.remoteName !== "origin") {
      return true;
    }

    const localBranchName = deriveLocalBranchNameFromRemoteRef(refName.name);
    return localBranchName.length === 0 || !localBranchNames.has(localBranchName);
  });
}

