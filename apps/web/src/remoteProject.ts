// Project IDs are host-local. Match relayed cards by repository identity across machines
// (v1 projectGrouping.ts:120-167 @916b5ccc1b2). Older hosts may omit the key.
import { stripManagedBareRepoSuffix } from "@goat2/contracts-rs";
import type { Goat2SidebarCard } from "./sidebar/cardShell.ts";

type RemoteCardFields = Pick<Goat2SidebarCard, "machine" | "engine"> & {
  readonly workspace?: { readonly root?: string | null | undefined } | null | undefined;
  readonly repositoryKey?: string | null | undefined;
};

export interface RemoteMatchMember {
  readonly root: string;
  readonly repositoryKey: string | null;
}

export interface RemoteCardMatchOptions<C = unknown> {
  /** Disable cross-checkout matches in separate mode. */
  readonly allowRepoGrouping?: boolean;
  /** Filter separate checkouts and path mismatches before selecting even a lone key match. */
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

// Managed worktrees end in worktrees/<repository>/<name>. Match the parent folder
// without its bare-cache suffix so a nested worktree still identifies the repository.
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

// Break repository ties by unique folder match, then canonical checkout. Even an excluded key
// match blocks folder-only fallback, which requires a unique candidate and a missing key on one side.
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

/** Local cards require a confirmed repository key. projectHoldingCard handles path containment. */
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
