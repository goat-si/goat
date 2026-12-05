// GOAT 2 seam (lane goat2_remote_workspace_identity): which of this host's projects a thread on another machine works in.
// Projects are per host: a relayed card's projectId names a project on its own machine (and the lanes this fleet
// launches with thread.launch carry none), so it never matches a project here. GOAT 1 keeps each machine's projects and
// groups them across machines by repository identity (packages/client-runtime/src/state/projectGrouping.ts:120-167
// deriveRepositoryScopedKey/deriveLogicalProjectKey @ 916b5ccc1b2), and the remote thread shows under the merged
// project. A relayed GOAT 2 card carries no repository identity, so the remote thread's repository folder (the last
// segment of its workspace root, else of its engine cwd) names the local project group whose folder has the same name.
// Limit: when two groups here share that folder name the thread matches none and keeps its own folder bucket.
import type { Goat2SidebarCard } from "./sidebar/cardShell.ts";

type RemoteCardFields = Pick<Goat2SidebarCard, "machine" | "engine"> & {
  readonly workspace?: { readonly root?: string | null | undefined } | null | undefined;
};

/** The last segment of a path (either separator, trailing separators ignored); "" for a root or an empty path. */
export function folderNameOf(path: string): string {
  return path.split(/[\\/]+/).filter(Boolean).at(-1) ?? "";
}

/**
 * The repository folder name of a thread on another machine: the last folder of its workspace root, else of its engine
 * cwd. A root that is itself a GOAT-managed worktree (a lane started inside another lane's worktree) sits at
 * `<worktrees dir>/<repository folder>/<name>` (goat2-host-worktree create.rs:865-885), so it names that folder.
 */
export function remoteRepositoryFolderOf(card: RemoteCardFields): string {
  const segments = (card.workspace?.root?.trim() || card.engine.cwd).split(/[\\/]+/).filter(Boolean);
  if (segments.length >= 3 && segments.at(-3) === "worktrees") return segments.at(-2) ?? "";
  return segments.at(-1) ?? "";
}

function isRemote(card: RemoteCardFields): boolean {
  return typeof card.machine?.nodeId === "string" && card.machine.nodeId.trim().length > 0;
}

/**
 * The one candidate (a project group, or a project) a remote card belongs to: the candidate one of whose folders has the
 * card's repository folder name. Null for a card on this machine, a card without a folder, no match or several matches.
 */
export function remoteCardMatch<C>(
  card: RemoteCardFields,
  candidates: Iterable<C>,
  foldersOf: (candidate: C) => Iterable<string>,
): C | null {
  if (!isRemote(card)) return null;
  const folder = remoteRepositoryFolderOf(card);
  if (folder === "") return null;
  let match: C | null = null;
  for (const candidate of candidates) {
    let hit = false;
    for (const root of foldersOf(candidate)) {
      if (folderNameOf(root) === folder) {
        hit = true;
        break;
      }
    }
    if (!hit) continue;
    if (match !== null) return null;
    match = candidate;
  }
  return match;
}
