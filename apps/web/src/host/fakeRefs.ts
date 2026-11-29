// Demo host list_refs (lane R-REF): goat2-host's listing rules (crates/goat2-host/src/vcs_refs.rs) over a fixed ref
// list, so scenes and tests see the real host's order, origin dedupe, kind filter, query and pages. The rules are v1's
// (GitVcsDriverCore.ts:3572-3617, gitBranchListQuery.ts:5-37, packages/shared/src/git.ts:100-106,330-347 @ 916b5ccc1b2).
import type { VcsListRefsResult, VcsRef } from "@goat2/contracts-rs";
import type { CommandBody } from "./wire.ts";

/** The list_refs fields after the ids (v1 VcsListRefsInput). */
export type ListRefsInput = Omit<CommandBody<"list_refs">, "type">;
/** One demo repository: its local branches and remote-tracking refs (newest first), and whether it has a remote
 * (the real host reads `git remote`, so a remote with nothing fetched still counts). */
export interface FakeRepo { readonly refs: ReadonlyArray<VcsRef>; readonly hasPrimaryRemote: boolean }

/** v1 GIT_LIST_BRANCHES_DEFAULT_LIMIT. */
const DEFAULT_LIMIT = 100;

/** v1 deriveLocalBranchNameFromRemoteRef: `origin/feature/x` -> `feature/x`. */
function localNameOf(remoteRef: string): string {
  const i = remoteRef.indexOf("/");
  return i <= 0 || i === remoteRef.length - 1 ? remoteRef : remoteRef.slice(i + 1);
}

/** `repo` undefined = the folder is not in a repository. */
export function listFakeRefs(repo: FakeRepo | undefined, input: ListRefsInput): VcsListRefsResult {
  if (!repo) return { refs: [], isRepo: false, hasPrimaryRemote: false, nextCursor: null, totalCount: 0 };
  const { refs } = repo;
  const localNames = new Set(refs.filter((ref) => !ref.isRemote).map((ref) => ref.name));
  const combined = input.includeMatchingRemoteRefs
    ? [...refs]
    : refs.filter((ref) => !ref.isRemote || ref.remoteName !== "origin" || !localNames.has(localNameOf(ref.name)));
  const rank = (ref: VcsRef) => (ref.current ? 0 : ref.isDefault ? 1 : 2);
  const sorted = combined.sort((a, b) => rank(a) - rank(b));
  const ofKind = input.refKind === "local" ? sorted.filter((ref) => !ref.isRemote)
    : input.refKind === "remote" ? sorted.filter((ref) => ref.isRemote) : sorted;
  const query = input.query?.trim().toLowerCase();
  const matching = query ? ofKind.filter((ref) => ref.name.toLowerCase().includes(query)) : ofKind;
  const cursor = input.cursor ?? 0;
  const page = matching.slice(cursor, cursor + (input.limit ?? DEFAULT_LIMIT));
  const end = cursor + page.length;
  return {
    isAtRepositoryRoot: true,
    refs: page,
    isRepo: true,
    hasPrimaryRemote: repo.hasPrimaryRemote,
    nextCursor: end < matching.length ? end : null,
    totalCount: matching.length,
  };
}
