// Pure folder-bucket grouping, collapse-alias handling, and artifact lookup for ThreadSidebarProjectsView.
import type { ScopedProjectRef } from "@goat2/contracts";
import type { SidebarProjectGroupingMode } from "@goat2/contracts/settings";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { cardFolderOf, projectFolderLabel, stripManagedBareRepoSuffix, trimFolder } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { derivePhysicalProjectKeyFromPath, type ProjectGroupingSettings } from "../logicalProject.ts";
import type { ProjectFaviconProject } from "../components/ProjectFavicon.tsx";
import { artifactsScopeKey, type ArtifactsFeed } from "../host/artifacts.ts";
import type { SidebarArtifactEntry } from "./SidebarProjectArtifacts.tsx";
import type { Goat2SidebarCard } from "./cardShell.ts";

export interface ProjectFolderBucket {
  readonly key: string;
  readonly displayName: string;
  /** The machine a single-remote-machine folder bucket belongs to; absent when local or spanning machines. */
  readonly machineName?: string | undefined;
  /** Distinguishing parent folder or repository owner shown when two visible buckets share a display name. */
  readonly pathHint?: string | undefined;
  /** Earlier keys of a folder bucket (per-folder and legacy per-machine repo keys) preserving collapse state. */
  readonly aliasKeys?: readonly string[] | undefined;
  readonly groupedProjectCount: number;
  readonly primaryProjectRef: ScopedProjectRef | null;
  readonly primaryProjectId: string | null;
  readonly workspaceRoot: string | null;
  /** The project a project bucket draws its logo from (ProjectFavicon); folder buckets draw a folder icon. */
  readonly project?: ProjectFaviconProject | undefined;
  readonly threads: EnvironmentThreadShell[];
  /** This machine's member project ids (GOAT Artifacts P1-D: the group's artifacts). */
  readonly localProjectIds?: readonly string[];
  /** Physical checkout override keys (`envId:normalizedPath`) for reversible group/ungroup menu actions. */
  readonly overrideKeys?: readonly string[] | undefined;
  /** True when the bucket carries a confirmed Git repository identity that supports grouping overrides. */
  readonly hasRepositoryIdentity?: boolean | undefined;
  /** True when this bucket is currently separated via an explicit per-checkout override. */
  readonly isSeparatedOverride?: boolean | undefined;
}

/** A project-less card's place among the folder buckets: its machine ("" here), repository key and folder. */
export interface FolderMember {
  readonly thread: EnvironmentThreadShell;
  readonly scope: string;
  readonly machineName: string | undefined;
  readonly repositoryKey: string | null;
  /** Optional shallow-safe 40-char lowercase hex root commit SHA for 2nd-tier grouping. */
  readonly rootCommitSha?: string | null | undefined;
  readonly root: string;
  /** The card's own working folder (used in `repository_path` mode to compute its repo-relative path). */
  readonly cardFolder?: string | undefined;
  /** Physical checkout path(s) of the card (worktreePath, cardFolder) for per-checkout override lookup. */
  readonly physicalPaths?: readonly string[] | undefined;
  readonly title: string;
  readonly exact: boolean;
}

export type GroupingPolicyInput = SidebarProjectGroupingMode | ProjectGroupingSettings | undefined;

export function normalizeGroupingSettings(input: GroupingPolicyInput): ProjectGroupingSettings {
  if (input === undefined) {
    return { sidebarProjectGroupingMode: "repository", sidebarProjectGroupingOverrides: {} };
  }
  if (typeof input === "string") {
    return { sidebarProjectGroupingMode: input, sidebarProjectGroupingOverrides: {} };
  }
  return input;
}

/**
 * Physical checkout path(s) of a card, most-specific first: explicit non-local `worktreePath`, then
 * `cardFolderOf(card)` (`workspace.root || engine.cwd`). Deliberately excludes `checkout.mainRoot`
 * so an override keyed by a linked worktree path is honored rather than falling back to the main checkout.
 */
export function cardPhysicalPathsOf(
  card: Pick<Goat2SidebarCard, "projectId" | "engine" | "workspace">,
): string[] {
  const paths: string[] = [];
  const worktreePath =
    card.workspace?.mode !== "local" && card.workspace?.worktreePath
      ? trimFolder(card.workspace.worktreePath)
      : "";
  if (worktreePath.length > 0) paths.push(worktreePath);
  const folder = cardFolderOf(card);
  if (folder.length > 0 && folder !== worktreePath) paths.push(folder);
  return paths;
}

/**
 * Resolves the effective grouping mode for a card on `envId` from its physical checkout path(s) and
 * `sidebarProjectGroupingOverrides`, reporting whether an explicit per-checkout override matched.
 */
export function cardGroupingResolutionOf(
  envId: string,
  physicalPaths: readonly (string | null | undefined)[],
  grouping: GroupingPolicyInput,
): { readonly mode: SidebarProjectGroupingMode; readonly overridden: boolean } {
  const settings = normalizeGroupingSettings(grouping);
  const overrides = settings.sidebarProjectGroupingOverrides;
  if (overrides) {
    for (const rawPath of physicalPaths) {
      const trimmed = rawPath ? trimFolder(rawPath) : "";
      if (trimmed.length === 0) continue;
      const override = overrides[derivePhysicalProjectKeyFromPath(envId, trimmed)];
      if (override !== undefined) return { mode: override, overridden: true };
    }
  }
  return { mode: settings.sidebarProjectGroupingMode, overridden: false };
}

/** A group's artifacts: this machine's of its member projects, and any machine's made by a thread it shows. */
export function bucketArtifacts(
  feed: ArtifactsFeed,
  bucket: ProjectFolderBucket,
  cardByKey: ReadonlyMap<string, Goat2SidebarCard>,
  keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string,
): SidebarArtifactEntry[] {
  const entries: SidebarArtifactEntry[] = [];
  const projectIds = new Set(bucket.localProjectIds ?? []);
  const threadsByMachine = new Map<string, { readonly machine: { readonly nodeId: string; readonly name: string } | null; readonly ids: Set<string> }>();
  for (const thread of bucket.threads) {
    const card = cardByKey.get(keyOf(thread));
    if (!card) continue;
    const nodeId = card.machine?.nodeId ?? "";
    const entry = threadsByMachine.get(nodeId) ?? { machine: card.machine ?? null, ids: new Set<string>() };
    entry.ids.add(card.id);
    threadsByMachine.set(nodeId, entry);
    if (!card.machine && card.projectId) projectIds.add(card.projectId);
  }
  const localThreads = threadsByMachine.get("")?.ids;
  for (const artifact of feed.scopes[artifactsScopeKey(null)]?.artifacts ?? []) {
    const byProject = artifact.projectId !== undefined && projectIds.has(artifact.projectId);
    const byThread = artifact.threadId !== undefined && localThreads?.has(artifact.threadId) === true;
    if (byProject || byThread) entries.push({ artifact, machine: null });
  }
  for (const { machine, ids } of threadsByMachine.values()) {
    if (machine === null) continue;
    for (const artifact of feed.scopes[artifactsScopeKey(machine)]?.artifacts ?? []) {
      if (artifact.threadId !== undefined && ids.has(artifact.threadId)) entries.push({ artifact, machine });
    }
  }
  return entries.sort((a, b) => b.artifact.createdAtMs - a.artifact.createdAtMs);
}

/** A project is collapsed under its key or, for a folder bucket, under a key one of its folders had before. */
export function bucketCollapsed(
  collapsed: ReadonlySet<string>,
  bucket: Pick<ProjectFolderBucket, "key" | "aliasKeys">,
): boolean {
  return collapsed.has(bucket.key) || (bucket.aliasKeys ?? []).some((alias) => collapsed.has(alias));
}

/** Opens a project: drops its key and every earlier key it was collapsed under. */
export function expandBucket(
  collapsed: Set<string>,
  bucket: Pick<ProjectFolderBucket, "key" | "aliasKeys">,
): void {
  collapsed.delete(bucket.key);
  for (const alias of bucket.aliasKeys ?? []) collapsed.delete(alias);
}

const AUXILIARY_CHECKOUT_RE = /(?:^|[_-])(review|shard|devbuild|bare)$|--[0-9a-f]{12}(?:\.git)?$/i;
const ROOT_COMMIT_SHA_RE = /^[0-9a-f]{40}$/;

function isAuxiliaryRoot(root: string): boolean {
  const leaf = root.split(/[\\/]+/).filter(Boolean).at(-1) ?? "";
  return leaf.length > 0 && AUXILIARY_CHECKOUT_RE.test(leaf);
}

function repoSlugOf(repositoryKey: string | null): string {
  if (!repositoryKey) return "";
  const baseKey = repositoryKey.split("::")[0] ?? repositoryKey;
  return baseKey.split("/").filter(Boolean).at(-1)?.toLowerCase() ?? "";
}

function repoOwnerHintOf(repositoryKey: string | null): string | null {
  if (!repositoryKey) return null;
  const baseKey = repositoryKey.split("::")[0] ?? repositoryKey;
  const parts = baseKey.split("/").filter(Boolean);
  if (parts.length >= 3) return parts.slice(1, -1).join("/");
  return baseKey;
}

/** Computes a card's repo-relative path under its exact `mainRoot`, or null when outside/unknown. */
export function repoRelativePathOf(folder: string, mainRoot: string): string | null {
  const normFolder = trimFolder(folder).replaceAll("\\", "/");
  const normRoot = trimFolder(mainRoot).replaceAll("\\", "/");
  if (normFolder.length === 0 || normRoot.length === 0) return null;
  if (normFolder === normRoot) return "";
  const prefix = normRoot.endsWith("/") ? normRoot : `${normRoot}/`;
  if (!normFolder.startsWith(prefix)) return null;
  return normFolder.slice(prefix.length);
}

interface MemberGroupingResolution {
  readonly repoKey: string | null;
  readonly rootCommitSha: string | null;
  readonly separatedOverride: boolean;
  readonly bucketRoot: string;
  readonly bucketTitle: string;
}

function normalizedRootCommitSha(value: string | null | undefined): string | null {
  const trimmed = value?.trim() ?? "";
  return ROOT_COMMIT_SHA_RE.test(trimmed) ? trimmed : null;
}

function resolveMemberGrouping(
  member: FolderMember,
  settings: ProjectGroupingSettings,
): MemberGroupingResolution {
  const envId = member.scope || GOAT2_ENVIRONMENT_ID;
  const physicalPaths = member.physicalPaths ?? (member.cardFolder ? [member.cardFolder] : [member.root]);
  const resolution = cardGroupingResolutionOf(envId, physicalPaths, settings);
  const separatedOverride = resolution.overridden && resolution.mode === "separate";
  const physicalRoot = physicalPaths.find((p) => p.trim().length > 0) ?? member.root;
  const bucketRoot = separatedOverride ? trimFolder(physicalRoot) : member.root;
  const bucketTitle = separatedOverride
    ? (projectFolderLabel(bucketRoot) ?? stripManagedBareRepoSuffix(member.title))
    : member.title;
  const rawKey = member.repositoryKey;
  if (resolution.mode === "separate") {
    return { repoKey: null, rootCommitSha: null, separatedOverride, bucketRoot, bucketTitle };
  }
  if (resolution.mode === "repository_path") {
    if (rawKey === null || !member.exact) {
      return { repoKey: null, rootCommitSha: null, separatedOverride: false, bucketRoot, bucketTitle };
    }
    const rel = repoRelativePathOf(member.cardFolder ?? member.root, member.root);
    if (rel === null) {
      return { repoKey: null, rootCommitSha: null, separatedOverride: false, bucketRoot, bucketTitle };
    }
    return {
      repoKey: rel.length === 0 ? rawKey : `${rawKey}::${rel}`,
      rootCommitSha: null,
      separatedOverride: false,
      bucketRoot,
      bucketTitle,
    };
  }
  return {
    repoKey: rawKey,
    rootCommitSha: normalizedRootCommitSha(member.rootCommitSha),
    separatedOverride: false,
    bucketRoot,
    bucketTitle,
  };
}

/**
 * Folder buckets of project-less cards:
 * - In `repository` mode (default), cards sharing the same confirmed `repositoryKey` merge across
 *   machines into a single `folder:repo:<repositoryKey>` bucket.
 * - As a guarded 2nd tier in `repository` mode, cards sharing a non-shallow `rootCommitSha` merge
 *   via permutation-invariant connected-component analysis only when the connected component holds
 *   at most one confirmed `repositoryKey` (never merging two distinct confirmed remote repos).
 * - In `repository_path` mode, cards merge only when both `repositoryKey` AND their exact repo-relative
 *   path under `checkout.mainRoot` match (`folder:repo:<repositoryKey>[::<relPath>]`).
 * - In `separate` mode (globally or via per-checkout `sidebarProjectGroupingOverrides`), cards group
 *   strictly by `(scope, root)` without cross-path or cross-machine repo merges; an explicit physical
 *   `separate` override on a linked worktree keeps that worktree in its own physical folder bucket.
 * - Unkeyed cards at `(scope, root)` join a keyed bucket at that exact `(scope, root)` only when all
 *   keyed cards at that path agree on one `repoKey` (never bridging two incompatible keys).
 */
export function folderBucketsOf(
  members: readonly FolderMember[],
  options?: {
    readonly groupingMode?: SidebarProjectGroupingMode | undefined;
    readonly grouping?: ProjectGroupingSettings | undefined;
  },
): ProjectFolderBucket[] {
  const settings: ProjectGroupingSettings = options?.grouping ?? {
    sidebarProjectGroupingMode: options?.groupingMode ?? "repository",
    sidebarProjectGroupingOverrides: {},
  };
  interface Node {
    up: Node | null;
    repoKey: string | null;
    rootSha: string | null;
    readonly memberRootSha: string | null;
    readonly separatedOverride: boolean;
    readonly bucketRoot: string;
    readonly bucketTitle: string;
    readonly member: FolderMember;
  }
  const top = (node: Node): Node => {
    let root = node;
    while (root.up !== null) root = root.up;
    for (let at: Node | null = node; at !== null && at !== root; ) {
      const next: Node | null = at.up;
      at.up = root;
      at = next;
    }
    return root;
  };
  const minSha = (a: string | null, b: string | null): string | null =>
    a === null ? b : b === null ? a : a < b ? a : b;
  const tryUnion = (left: Node, right: Node): void => {
    const a = top(left);
    const b = top(right);
    if (a === b) return;
    if (a.repoKey !== null && b.repoKey !== null && a.repoKey !== b.repoKey) return;
    const mergedKey = a.repoKey ?? b.repoKey;
    const mergedSha = minSha(a.rootSha, b.rootSha);
    a.up = b;
    b.repoKey = mergedKey;
    b.rootSha = mergedSha;
  };

  const nodes: Node[] = members.map((member) => {
    const resolved = resolveMemberGrouping(member, settings);
    return {
      up: null,
      repoKey: resolved.repoKey,
      rootSha: resolved.rootCommitSha,
      memberRootSha: resolved.rootCommitSha,
      separatedOverride: resolved.separatedOverride,
      bucketRoot: resolved.bucketRoot,
      bucketTitle: resolved.bucketTitle,
      member,
    };
  });

  // Pass 1: union cards that share an effective repository grouping key across machines.
  const firstByRepo = new Map<string, Node>();
  for (const node of nodes) {
    const key = node.repoKey;
    if (key === null) continue;
    const first = firstByRepo.get(key);
    if (first === undefined) firstByRepo.set(key, node);
    else tryUnion(node, first);
  }

  // Pass 1b: permutation-invariant 2nd-tier Root Commit SHA union across Pass 1 components.
  // Only cards whose effective grouping mode is `repository` carry a non-null `memberRootSha`.
  const shasByComp = new Map<Node, Set<string>>();
  const compsBySha = new Map<string, Set<Node>>();
  for (const node of nodes) {
    const sha = node.memberRootSha;
    if (sha === null) continue;
    const comp = top(node);
    let compShas = shasByComp.get(comp);
    if (!compShas) {
      compShas = new Set();
      shasByComp.set(comp, compShas);
    }
    compShas.add(sha);
    let shaComps = compsBySha.get(sha);
    if (!shaComps) {
      shaComps = new Set();
      compsBySha.set(sha, shaComps);
    }
    shaComps.add(comp);
  }
  const visitedComps = new Set<Node>();
  const conflictedShas = new Set<string>();
  for (const startComp of shasByComp.keys()) {
    if (visitedComps.has(startComp)) continue;
    const cc: Node[] = [];
    const queue: Node[] = [startComp];
    visitedComps.add(startComp);
    for (let i = 0; i < queue.length; i += 1) {
      const curr = queue[i];
      if (!curr) continue;
      cc.push(curr);
      for (const sha of shasByComp.get(curr) ?? []) {
        for (const neighbor of compsBySha.get(sha) ?? []) {
          if (!visitedComps.has(neighbor)) {
            visitedComps.add(neighbor);
            queue.push(neighbor);
          }
        }
      }
    }
    const distinctKeys = new Set<string>();
    for (const comp of cc) {
      if (comp.repoKey !== null) distinctKeys.add(comp.repoKey);
    }
    if (distinctKeys.size <= 1) {
      const [first, ...rest] = cc;
      if (first) for (const other of rest) tryUnion(other, first);
    } else {
      // Conflicting confirmed remotes share a root commit (e.g. template clones or distinct forks):
      // never merge across distinct repoKeys, never share collapse aliases on these SHAs, and
      // union only unkeyed components that share a SHA.
      for (const comp of cc) {
        for (const sha of shasByComp.get(comp) ?? []) conflictedShas.add(sha);
      }
      const unkeyedSet = new Set(cc.filter((comp) => comp.repoKey === null));
      const seenUnkeyed = new Set<Node>();
      for (const uStart of unkeyedSet) {
        if (seenUnkeyed.has(uStart)) continue;
        const sub: Node[] = [];
        const uQueue: Node[] = [uStart];
        seenUnkeyed.add(uStart);
        for (let i = 0; i < uQueue.length; i += 1) {
          const curr = uQueue[i];
          if (!curr) continue;
          sub.push(curr);
          for (const sha of shasByComp.get(curr) ?? []) {
            for (const neighbor of compsBySha.get(sha) ?? []) {
              if (unkeyedSet.has(neighbor) && !seenUnkeyed.has(neighbor)) {
                seenUnkeyed.add(neighbor);
                uQueue.push(neighbor);
              }
            }
          }
        }
        const [first, ...rest] = sub;
        if (first) for (const other of rest) tryUnion(other, first);
      }
    }
  }

  // Pass 2: union cards at the exact same `(scope, bucketRoot)`, keeping explicitly separated checkouts
  // isolated from non-separated nodes and refusing to bridge conflicting repoKeys.
  const nodesByRoot = new Map<string, Node[]>();
  for (const node of nodes) {
    const partition = node.separatedOverride ? "sep" : "root";
    const rootKey = `${partition}\0${node.member.scope}\0${node.bucketRoot}`;
    const list = nodesByRoot.get(rootKey);
    if (list) list.push(node);
    else nodesByRoot.set(rootKey, [node]);
  }
  for (const sameRoot of nodesByRoot.values()) {
    const distinctKeys = new Set<string>();
    for (const node of sameRoot) {
      if (node.repoKey !== null) distinctKeys.add(node.repoKey);
    }
    if (distinctKeys.size <= 1) {
      const [first, ...rest] = sameRoot;
      if (first) for (const other of rest) tryUnion(other, first);
    } else {
      // Conflicting repoKeys on the same path: only union unkeyed cards with each other, never across keys.
      const unkeyed = sameRoot.filter((node) => node.repoKey === null);
      const [first, ...rest] = unkeyed;
      if (first) for (const other of rest) tryUnion(other, first);
    }
  }

  const groups = new Map<
    Node,
    { readonly repoKey: string | null; readonly rootSha: string | null; readonly nodes: Node[] }
  >();
  for (const node of nodes) {
    const root = top(node);
    const existing = groups.get(root);
    if (existing) existing.nodes.push(node);
    else groups.set(root, { repoKey: root.repoKey, rootSha: root.rootSha, nodes: [node] });
  }

  const scopePrefix = (scope: string) => (scope === "" ? "" : `@${scope}:`);
  const buckets = [...groups.values()].flatMap(({ repoKey, rootSha, nodes: groupNodes }) => {
    const slug = repoSlugOf(repoKey);
    const [namedNode] = groupNodes.toSorted((a, b) => {
      const aClean = !isAuxiliaryRoot(a.bucketRoot);
      const bClean = !isAuxiliaryRoot(b.bucketRoot);
      const aSlug = slug.length > 0 && stripManagedBareRepoSuffix(a.bucketTitle).toLowerCase() === slug;
      const bSlug = slug.length > 0 && stripManagedBareRepoSuffix(b.bucketTitle).toLowerCase() === slug;
      return (
        Number(bClean && bSlug) - Number(aClean && aSlug) ||
        Number(bClean) - Number(aClean) ||
        Number(bSlug) - Number(aSlug) ||
        Number(b.member.exact) - Number(a.member.exact) ||
        Number(a.member.scope !== "") - Number(b.member.scope !== "") ||
        a.bucketRoot.length - b.bucketRoot.length ||
        a.bucketRoot.localeCompare(b.bucketRoot)
      );
    });
    if (namedNode === undefined) return [];
    const scopes = new Set(groupNodes.map((n) => n.member.scope));
    const singleRemoteMachine =
      scopes.size === 1 && !scopes.has("") ? namedNode.member.machineName : undefined;
    const key =
      repoKey !== null
        ? `folder:repo:${repoKey}`
        : rootSha !== null
          ? `folder:root:${rootSha}`
          : `folder:${scopePrefix(namedNode.member.scope)}${namedNode.bucketRoot}`;
    const aliasSet = new Set<string>();
    const overrideKeySet = new Set<string>();
    let hasRepoId = false;
    let allSeparatedOverride = true;
    for (const node of groupNodes) {
      const prefix = scopePrefix(node.member.scope);
      aliasSet.add(`folder:${prefix}${node.bucketRoot}`);
      if (repoKey !== null) aliasSet.add(`folder:${prefix}repo:${repoKey}`);
      if (node.memberRootSha !== null && !conflictedShas.has(node.memberRootSha)) {
        aliasSet.add(`folder:root:${node.memberRootSha}`);
      }
      if (node.member.repositoryKey !== null || node.memberRootSha !== null) hasRepoId = true;
      if (!node.separatedOverride) allSeparatedOverride = false;
      const envId = node.member.scope || GOAT2_ENVIRONMENT_ID;
      const phys = node.member.physicalPaths?.[0] ?? node.member.cardFolder ?? node.bucketRoot;
      if (phys.trim().length > 0) {
        overrideKeySet.add(derivePhysicalProjectKeyFromPath(envId, trimFolder(phys)));
      }
    }
    aliasSet.delete(key);
    const displayName = stripManagedBareRepoSuffix(namedNode.bucketTitle);
    return [{
      key,
      aliasKeys: [...aliasSet],
      repoKey,
      // Keyed repository and root-SHA buckets collide globally by displayName; unkeyed folder
      // buckets are already distinguished across machines by machineName.
      disambiguationScope: repoKey !== null ? "repo" : rootSha !== null ? "root" : (singleRemoteMachine ?? ""),
      root: namedNode.bucketRoot,
      displayName,
      machineName: singleRemoteMachine,
      groupedProjectCount: 1,
      primaryProjectRef: null,
      primaryProjectId: null,
      workspaceRoot: null,
      threads: groupNodes.map((node) => node.member.thread),
      overrideKeys: [...overrideKeySet],
      hasRepositoryIdentity: hasRepoId,
      isSeparatedOverride: hasRepoId && allSeparatedOverride,
    }];
  });

  const sameName = new Map<string, typeof buckets>();
  for (const bucket of buckets) {
    const name = `${bucket.disambiguationScope}\0${bucket.displayName}`;
    const list = sameName.get(name);
    if (list) list.push(bucket);
    else sameName.set(name, [bucket]);
  }
  const hints = new Map<string, string>();
  for (const clash of sameName.values()) {
    if (clash.length < 2) continue;
    const parentsOf = clash.map((bucket) => ({
      key: bucket.key,
      repoKey: bucket.repoKey,
      parents: bucket.root.split(/[\\/]/).filter(Boolean).slice(0, -1),
    }));
    const longest = Math.max(...parentsOf.map(({ parents }) => parents.length));
    let depth = 1;
    while (
      depth < longest &&
      new Set(parentsOf.map(({ parents }) => parents.slice(-depth).join("/"))).size < clash.length
    ) {
      depth += 1;
    }
    const parentHints = parentsOf.map(({ parents }) => parents.slice(-depth).join("/") || "/");
    const uniqueParents = new Set(parentHints).size === clash.length;
    for (const [i, entry] of parentsOf.entries()) {
      const parentHint = parentHints[i] ?? "/";
      hints.set(
        entry.key,
        uniqueParents ? parentHint : (repoOwnerHintOf(entry.repoKey) ?? parentHint),
      );
    }
  }
  return buckets.map(({ repoKey: _repoKey, disambiguationScope: _scope, root: _root, ...bucket }) => ({
    ...bucket,
    pathHint: hints.get(bucket.key),
  }));
}
