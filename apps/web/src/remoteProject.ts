// GOAT 2 seam (lane goat2_remote_workspace_identity): which of this host's projects a thread on another machine works in.
// Projects are per host: a relayed card's projectId names a project on its own machine (and the lanes this fleet
// launches with thread.launch carry none), so it never matches a project here. GOAT 1 keeps each machine's projects and
// groups them across machines by repository identity (packages/client-runtime/src/state/projectGrouping.ts:120-167
// deriveRepositoryScopedKey/deriveLogicalProjectKey @ 916b5ccc1b2), and the remote thread shows under the merged
// project. The owning host serves its folder's repository grouping key on the card (ThreadCard.repositoryKey, the
// key v1 groups by): a card with one joins the project here with that key. A card without one (an older host, a
// folder without a git remote, a key not read yet) and a project here without an identity are matched by their
// repository folder name (the last segment of the workspace root, else of the engine cwd) as a fallback.
// Limit: when two projects here match equally the thread matches none and keeps its own folder bucket.
import { stripManagedBareRepoSuffix } from "@goat2/contracts-rs";
import type { Goat2SidebarCard } from "./sidebar/cardShell.ts";

type RemoteCardFields = Pick<Goat2SidebarCard, "machine" | "engine"> & {
  readonly workspace?: { readonly root?: string | null | undefined } | null | undefined;
  readonly repositoryKey?: string | null | undefined;
};

/** A project folder a remote card may belong to, with that project's repository grouping key when it has one. */
export interface RemoteMatchMember {
  readonly root: string;
  readonly repositoryKey: string | null;
}

export interface RemoteCardMatchOptions<C = unknown> {
  /**
   * When false (e.g. global `separate` grouping mode), cards never merge across physical checkouts
   * into another group.
   */
  readonly allowRepoGrouping?: boolean;
  /**
   * Predicate filtering candidates eligible to receive repo-key matches under the active grouping
   * policy (e.g. excluding per-checkout `separate` overrides, and in `repository_path` mode requiring
   * a matching repo-relative path key). Applied BEFORE `only(byKey)` so a single excluded/separated
   * candidate never absorbs unmatched same-repo cards.
   */
  readonly isEligibleKeyCandidate?: (candidate: C, repositoryKey: string) => boolean;
}

/** The last segment of a path (either separator, trailing separators ignored); "" for a root or an empty path. */
export function folderNameOf(path: string): string {
  return path.split(/[\\/]+/).filter(Boolean).at(-1) ?? "";
}

function normalizedFolderNameOf(path: string): string {
  return stripManagedBareRepoSuffix(folderNameOf(path));
}

function repoSlugOf(repositoryKey: string): string {
  return repositoryKey.split("/").filter(Boolean).at(-1)?.toLowerCase() ?? "";
}

const AUXILIARY_CHECKOUT_RE = /(?:^|[_-])(review|shard|devbuild|bare)$|--[0-9a-f]{12}(?:\.git)?$/i;

function isAuxiliaryCheckoutRoot(root: string): boolean {
  const leaf = folderNameOf(root);
  return leaf.length > 0 && AUXILIARY_CHECKOUT_RE.test(leaf);
}

/**
 * The repository folder name of a thread on another machine: the last folder of its workspace root, else of its engine
 * cwd. A root that is itself a GOAT-managed worktree (a lane started inside another lane's worktree) sits at
 * `<worktrees dir>/<repository folder>/<name>` (goat2-host-worktree create.rs:865-885), so it names that folder.
 * Managed bare-repository cache suffixes (`<repo>--<sha256_12>.git`) are stripped for matching.
 */
export function remoteRepositoryFolderOf(card: RemoteCardFields): string {
  const segments = (card.workspace?.root?.trim() || card.engine.cwd).split(/[\\/]+/).filter(Boolean);
  const raw = segments.length >= 3 && segments.at(-3) === "worktrees"
    ? (segments.at(-2) ?? "")
    : (segments.at(-1) ?? "");
  return stripManagedBareRepoSuffix(raw);
}

function isRemote(card: RemoteCardFields): boolean {
  return typeof card.machine?.nodeId === "string" && card.machine.nodeId.trim().length > 0;
}

function only<C>(matches: ReadonlyArray<C>): C | null {
  return matches.length === 1 ? (matches[0] ?? null) : null;
}

function pickCanonicalKeyCandidate<C>(
  key: string,
  eligible: ReadonlyArray<C>,
  membersOf: (candidate: C) => Iterable<RemoteMatchMember>,
): C | null {
  if (eligible.length === 0) return null;
  if (eligible.length === 1) return eligible[0] ?? null;

  const slug = repoSlugOf(key);
  let best: C | null = null;
  let bestRank = Number.POSITIVE_INFINITY;
  let bestRootLen = Number.POSITIVE_INFINITY;
  for (const candidate of eligible) {
    let rank = 3;
    let shortestRoot = Number.POSITIVE_INFINITY;
    for (const member of membersOf(candidate)) {
      if (member.repositoryKey !== key) continue;
      const aux = isAuxiliaryCheckoutRoot(member.root);
      const slugMatch = slug.length > 0 && normalizedFolderNameOf(member.root).toLowerCase() === slug;
      const memberRank = !aux && slugMatch ? 0 : !aux ? 1 : 2;
      if (memberRank < rank || (memberRank === rank && member.root.length < shortestRoot)) {
        rank = memberRank;
        shortestRoot = member.root.length;
      }
    }
    if (rank < bestRank || (rank === bestRank && shortestRoot < bestRootLen)) {
      best = candidate;
      bestRank = rank;
      bestRootLen = shortestRoot;
    }
  }
  return best ?? eligible[0] ?? null;
}

/**
 * The one candidate (a project group, or a project) a remote card belongs to. A card with a repository key matches the
 * eligible candidates with a member of that key (preferring an exact unique match, then folder match, then a
 * deterministic canonical representative); with no same-key candidate, or without a key, it matches by folder name
 * among members whose project has no repository identity (any member when the card has no key). Null for a card on this
 * machine, when grouping is disabled (`separate`), no eligible match, or an ambiguous folder-only match.
 */
export function remoteCardMatch<C>(
  card: RemoteCardFields,
  candidates: Iterable<C>,
  membersOf: (candidate: C) => Iterable<RemoteMatchMember>,
  options?: RemoteCardMatchOptions<C>,
): C | null {
  if (!isRemote(card) || options?.allowRepoGrouping === false) return null;
  const key = card.repositoryKey?.trim() || null;
  const folder = remoteRepositoryFolderOf(card);
  const eligibleCheck = options?.isEligibleKeyCandidate;
  const byKey: C[] = [];
  const byKeyAndFolder: C[] = [];
  const byFolder: C[] = [];
  let sawAnyKeyMatch = false;
  for (const candidate of candidates) {
    let keyHit = false;
    let folderHit = false;
    let fallbackHit = false;
    for (const member of membersOf(candidate)) {
      const sameFolder = folder !== "" && normalizedFolderNameOf(member.root) === folder;
      if (key !== null && member.repositoryKey === key) {
        keyHit = true;
        if (sameFolder) folderHit = true;
      }
      // A project here with its own identity is another repository unless the keys agree.
      if (sameFolder && (key === null || member.repositoryKey === null)) fallbackHit = true;
    }
    if (keyHit && key !== null) {
      sawAnyKeyMatch = true;
      if (!eligibleCheck || eligibleCheck(candidate, key)) {
        byKey.push(candidate);
        if (folderHit) byKeyAndFolder.push(candidate);
      }
    }
    if (fallbackHit) byFolder.push(candidate);
  }
  if (sawAnyKeyMatch && key !== null) {
    if (byKey.length === 0) return null;
    return only(byKey) ?? only(byKeyAndFolder) ?? pickCanonicalKeyCandidate(key, byKey, membersOf);
  }
  return only(byFolder);
}

/**
 * Matches a local project-less card against local project groups by confirmed `repositoryKey` only
 * (never by folder name alone, since local path containment is handled by `projectHoldingCard`).
 */
export function localCardRepoMatch<C>(
  card: RemoteCardFields,
  candidates: Iterable<C>,
  membersOf: (candidate: C) => Iterable<RemoteMatchMember>,
  options?: RemoteCardMatchOptions<C>,
): C | null {
  if (isRemote(card) || options?.allowRepoGrouping === false) return null;
  const key = card.repositoryKey?.trim() || null;
  if (key === null) return null;
  const folder = remoteRepositoryFolderOf(card);
  const eligibleCheck = options?.isEligibleKeyCandidate;
  const byKey: C[] = [];
  const byKeyAndFolder: C[] = [];
  for (const candidate of candidates) {
    let keyHit = false;
    let folderHit = false;
    for (const member of membersOf(candidate)) {
      if (member.repositoryKey !== key) continue;
      keyHit = true;
      if (folder !== "" && normalizedFolderNameOf(member.root) === folder) folderHit = true;
    }
    if (keyHit && (!eligibleCheck || eligibleCheck(candidate, key))) {
      byKey.push(candidate);
      if (folderHit) byKeyAndFolder.push(candidate);
    }
  }
  if (byKey.length === 0) return null;
  return only(byKey) ?? only(byKeyAndFolder) ?? pickCanonicalKeyCandidate(key, byKey, membersOf);
}
