// GOAT 2 seam (lane F): the host's projects (subscribe_projects) as v1's project snapshots for the thread sidebar's
// project scope (v1 hooks/useSidebarProjectGroups.ts:33-39 builds them with buildSidebarProjectSnapshots).
// The wire project is v1's project shell (OrchestrationProjectShell), but GOAT 2 keeps enum values it does not know
// (crates/goat2-contracts/src/project.rs: script icons, env modes), which wireProject normalizes for v1's schema.
// Each project is decoded on its own and one v1 cannot read is left out and logged, so one
// newer project never empties the sidebar.
import type { EnvironmentProject } from "@goat2/client-runtime/state/models";
import {
  DEFAULT_CLIENT_SETTINGS,
  type SidebarProjectGroupingMode,
  type SidebarProjectSortOrder,
  type SidebarThreadSortOrder,
} from "@goat2/contracts/settings";
import { OrchestrationProjectShell, repositoryGroupingKeyOf, type ProjectId, type RepositoryIdentity } from "@goat2/contracts";
import { toSortableTimestamp } from "@goat2/client/thread-sort";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type { Project as WireProject } from "@goat2/contracts-rs";
import { cardFolderOf, projectHoldingCard, trimFolder } from "@goat2/contracts-rs";
import { derivePhysicalProjectKey, type ProjectGroupingSettings } from "../logicalProject";
import { buildSidebarProjectSnapshots, type SidebarProjectSnapshot } from "../sidebarProjectGrouping";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import type { Goat2SidebarCard } from "./cardShell";
import { normalizeWireProject } from "../wireProject";
import { localCardRepoMatch, remoteCardMatch, type RemoteCardMatchOptions, type RemoteMatchMember } from "../remoteProject.ts";
import {
  cardGroupingResolutionOf,
  cardPhysicalPathsOf,
  normalizeGroupingSettings,
  repoRelativePathOf,
  type GroupingPolicyInput,
} from "./projectFolderBuckets.ts";
import { sortProjectSnapshots } from "./sidebarProjectActivity.ts";

const decodeProject = Schema.decodeUnknownOption(Schema.toCodecJson(OrchestrationProjectShell));
const projectCache = new WeakMap<ReadonlyArray<WireProject>, ReadonlyArray<EnvironmentProject>>();

/** The host's projects as v1 EnvironmentProjects; archived and deleted ones left out, ones v1 cannot decode skipped. */
export function environmentProjectsOf(projects: ReadonlyArray<WireProject>): ReadonlyArray<EnvironmentProject> {
  const hit = projectCache.get(projects);
  if (hit) return hit;
  const out: EnvironmentProject[] = [];
  for (const project of projects) {
    if (project.archivedAt || project.deletedAt) continue;
    const decoded = decodeProject(normalizeWireProject(project));
    if (Option.isNone(decoded)) {
      console.error("v1 sidebar: a project v1 cannot decode", { projectId: project.id });
      continue;
    }
    out.push({ ...decoded.value, environmentId: GOAT2_ENVIRONMENT_ID });
  }
  projectCache.set(projects, out);
  return out;
}

export interface SidebarProjectGroupsOptions {
  readonly grouping?: ProjectGroupingSettings;
  readonly sortOrder?: SidebarProjectSortOrder;
  readonly cards?: Readonly<Record<string, Goat2SidebarCard>>;
}

interface GroupCacheEntry {
  readonly mode: ProjectGroupingSettings["sidebarProjectGroupingMode"];
  readonly overridesKey: string;
  readonly canonical: SidebarProjectSnapshot[];
  readonly sortOrder: SidebarProjectSortOrder;
  readonly cards: WeakRef<Readonly<Record<string, Goat2SidebarCard>>> | undefined;
  readonly groups: SidebarProjectSnapshot[];
}

const groupCache = new WeakMap<ReadonlyArray<EnvironmentProject>, GroupCacheEntry>();

/** Per group list, per grouping policy key, per card object: the group a thread on another machine sits under. */
const remoteGroupCache = new WeakMap<
  ReadonlyArray<SidebarProjectSnapshot>,
  Map<string, WeakMap<object, SidebarProjectSnapshot | null>>
>();

function groupingPolicyCacheKey(grouping: GroupingPolicyInput): string {
  const settings = normalizeGroupingSettings(grouping);
  return `${settings.sidebarProjectGroupingMode}\0${serializeGroupingOverrides(settings.sidebarProjectGroupingOverrides)}`;
}

function cardEffectiveGrouping(
  card: Goat2SidebarCard,
  grouping: GroupingPolicyInput,
): { readonly mode: SidebarProjectGroupingMode; readonly overridden: boolean } {
  const envId = card.machine?.nodeId.trim() || GOAT2_ENVIRONMENT_ID;
  return cardGroupingResolutionOf(envId, cardPhysicalPathsOf(card), grouping);
}

function isSameOrInsidePath(path: string, root: string): boolean {
  if (path === root) return true;
  const sep = root.includes("\\") && !root.includes("/") ? "\\" : "/";
  const prefix = root.endsWith("/") || root.endsWith("\\") ? root : `${root}${sep}`;
  return path.startsWith(prefix);
}

function physicalProjectHoldingPaths(
  paths: readonly string[],
  localGroupRoots: ReadonlyArray<{ readonly id: string; readonly workspaceRoot: string }>,
): string | undefined {
  let bestId: string | undefined;
  let bestLen = -1;
  for (const project of localGroupRoots) {
    const root = trimFolder(project.workspaceRoot);
    if (root.length === 0 || root === "~") continue;
    if (paths.some((path) => isSameOrInsidePath(path, root)) && root.length > bestLen) {
      bestId = project.id;
      bestLen = root.length;
    }
  }
  return bestId;
}

/** True when a group participates in repository-level grouping rather than being explicitly separated. */
function isRepoGroupedSnapshot(group: SidebarProjectSnapshot): boolean {
  if (group.repositoryIdentity == null) return true;
  return group.projectKey !== derivePhysicalProjectKey(group);
}

/** Expected `repository_path` logical key for a card when its host reported an exact `checkout.mainRoot`. */
function cardRepoPathKeyOf(card: Goat2SidebarCard, repositoryKey: string): string | null {
  const mainRoot = card.checkout?.mainRoot?.trim();
  if (!mainRoot) return null;
  const rel = repoRelativePathOf(cardFolderOf(card), mainRoot);
  if (rel === null) return null;
  return rel.length === 0 ? repositoryKey : `${repositoryKey}::${rel}`;
}

function repoMatchOptions(
  card: Goat2SidebarCard,
  grouping: GroupingPolicyInput,
): RemoteCardMatchOptions<SidebarProjectSnapshot> {
  const { mode } = cardEffectiveGrouping(card, grouping);
  if (mode === "separate") {
    return { allowRepoGrouping: false };
  }
  if (mode === "repository_path") {
    return {
      allowRepoGrouping: true,
      isEligibleKeyCandidate: (group, key) => {
        if (!isRepoGroupedSnapshot(group)) return false;
        const expected = cardRepoPathKeyOf(card, key);
        return expected !== null && group.projectKey === expected;
      },
    };
  }
  return {
    allowRepoGrouping: true,
    isEligibleKeyCandidate: (group) => isRepoGroupedSnapshot(group),
  };
}

/**
 * The project group a thread on another machine belongs to here (No project left out): the group of the card's
 * repository key, else the one whose folder its repository folder names (remoteProject.ts; GOAT 1 merges a machine's
 * project into the group by repository identity, projectGrouping.ts:120-167). Null for a thread on this machine.
 */
export function remoteCardGroupOf(
  card: Goat2SidebarCard,
  groups: ReadonlyArray<SidebarProjectSnapshot>,
  grouping: GroupingPolicyInput = "repository",
): SidebarProjectSnapshot | null {
  if (!card.machine) return null;
  const policyKey = groupingPolicyCacheKey(grouping);
  let byPolicy = remoteGroupCache.get(groups);
  if (byPolicy === undefined) {
    byPolicy = new Map();
    remoteGroupCache.set(groups, byPolicy);
  }
  let byCard = byPolicy.get(policyKey);
  if (byCard === undefined) {
    byCard = new WeakMap();
    byPolicy.set(policyKey, byCard);
  }
  const hit = byCard.get(card);
  if (hit !== undefined) return hit;
  const group = remoteCardMatch(
    card,
    groups.filter((candidate) => !candidate.isScratch),
    groupMembers,
    repoMatchOptions(card, grouping),
  );
  byCard.set(card, group);
  return group;
}

/**
 * Matches a local project-less card (`!card.machine && card.projectId === null`) to a local project group:
 * first by workspace containment (`projectHoldingCard`), else by confirmed `repositoryKey` under the active
 * grouping policy (respecting `separate`, `repository_path`, and per-checkout `separate` overrides on both
 * source and destination checkouts).
 */
export function localCardGroupOf(
  card: Goat2SidebarCard,
  groups: ReadonlyArray<SidebarProjectSnapshot>,
  localGroupRoots: ReadonlyArray<{ readonly id: string; readonly workspaceRoot: string }>,
  grouping: GroupingPolicyInput = "repository",
): string | undefined {
  if (card.machine || card.projectId != null) return undefined;
  const { mode, overridden } = cardEffectiveGrouping(card, grouping);
  // An explicit per-checkout `separate` override on a linked worktree keeps it out of its main checkout's
  // registered project; only direct physical containment matches.
  const held =
    overridden && mode === "separate"
      ? physicalProjectHoldingPaths(cardPhysicalPathsOf(card), localGroupRoots)
      : projectHoldingCard(card, localGroupRoots)?.id;
  if (held !== undefined) return held;
  if (mode === "separate") return undefined;
  return (
    localCardRepoMatch(
      card,
      groups.filter((candidate) => !candidate.isScratch),
      groupMembers,
      repoMatchOptions(card, grouping),
    )?.projectKey ?? undefined
  );
}

const keyOfIdentity = (identity: RepositoryIdentity | null | undefined): string | null =>
  identity ? repositoryGroupingKeyOf(identity) : null;

function groupMembers(group: SidebarProjectSnapshot): RemoteMatchMember[] {
  return [
    { root: group.workspaceRoot, repositoryKey: keyOfIdentity(group.repositoryIdentity) },
    ...group.memberProjects.map((member) => ({ root: member.workspaceRoot, repositoryKey: keyOfIdentity(member.repositoryIdentity) })),
  ];
}

function isProjectGroupingSettings(
  options: ProjectGroupingSettings | SidebarProjectGroupsOptions | undefined,
): options is ProjectGroupingSettings {
  return options !== undefined && "sidebarProjectGroupingMode" in options;
}

function serializeGroupingOverrides(
  overrides: Readonly<Record<string, string>> | undefined,
): string {
  if (!overrides) return "";
  const entries = Object.entries(overrides);
  if (entries.length === 0) return "";
  entries.sort(([left], [right]) => (left < right ? -1 : left > right ? 1 : 0));
  return JSON.stringify(entries);
}


const CLIENT_SETTINGS_STORAGE_KEY = "goat2:v1-client-settings";

function isGroupingMode(value: unknown): value is SidebarProjectGroupingMode {
  return value === "repository" || value === "repository_path" || value === "separate";
}

function isProjectSortOrder(value: unknown): value is SidebarProjectSortOrder {
  return value === "updated_at" || value === "created_at" || value === "manual";
}

function readFallbackSidebarProjectPrefs(): {
  readonly grouping: ProjectGroupingSettings;
  readonly sortOrder: SidebarProjectSortOrder;
} {
  const defaults = {
    grouping: {
      sidebarProjectGroupingMode: DEFAULT_CLIENT_SETTINGS.sidebarProjectGroupingMode,
      sidebarProjectGroupingOverrides: DEFAULT_CLIENT_SETTINGS.sidebarProjectGroupingOverrides,
    },
    sortOrder: DEFAULT_CLIENT_SETTINGS.sidebarProjectSortOrder,
  };
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") return defaults;
    const raw = window.localStorage.getItem(CLIENT_SETTINGS_STORAGE_KEY);
    if (!raw) return defaults;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return defaults;
    const rec = parsed as Record<string, unknown>;
    const mode = isGroupingMode(rec.sidebarProjectGroupingMode)
      ? rec.sidebarProjectGroupingMode
      : defaults.grouping.sidebarProjectGroupingMode;
    const overrides: Record<string, SidebarProjectGroupingMode> = {};
    if (typeof rec.sidebarProjectGroupingOverrides === "object" && rec.sidebarProjectGroupingOverrides !== null) {
      for (const [k, v] of Object.entries(rec.sidebarProjectGroupingOverrides as Record<string, unknown>)) {
        if (isGroupingMode(v)) overrides[k] = v;
      }
    }
    const sortOrder = isProjectSortOrder(rec.sidebarProjectSortOrder)
      ? rec.sidebarProjectSortOrder
      : defaults.sortOrder;
    return {
      grouping: { sidebarProjectGroupingMode: mode, sidebarProjectGroupingOverrides: overrides },
      sortOrder,
    };
  } catch {
    return defaults;
  }
}

/** v1 useSidebarProjectGroups for GOAT 2's one environment (honors sidebarProjectGroupingMode, overrides, and sidebarProjectSortOrder). */
export function sidebarProjectGroupsOf(
  projects: ReadonlyArray<EnvironmentProject>,
  options?: ProjectGroupingSettings | SidebarProjectGroupsOptions,
): SidebarProjectSnapshot[] {
  const fallback =
    options !== undefined &&
    !isProjectGroupingSettings(options) &&
    options.grouping !== undefined &&
    options.sortOrder !== undefined
      ? null
      : readFallbackSidebarProjectPrefs();
  const grouping = isProjectGroupingSettings(options)
    ? options
    : (options?.grouping ?? fallback?.grouping ?? {
        sidebarProjectGroupingMode: DEFAULT_CLIENT_SETTINGS.sidebarProjectGroupingMode,
        sidebarProjectGroupingOverrides: DEFAULT_CLIENT_SETTINGS.sidebarProjectGroupingOverrides,
      });
  const sortOrder = isProjectGroupingSettings(options)
    ? (fallback?.sortOrder ?? DEFAULT_CLIENT_SETTINGS.sidebarProjectSortOrder)
    : (options?.sortOrder ?? fallback?.sortOrder ?? DEFAULT_CLIENT_SETTINGS.sidebarProjectSortOrder);
  // Manual order depends only on the projects and grouping preferences. Retain the
  // cached copy (and its row lookup) across local and relayed card revisions.
  const cards = sortOrder === "manual" || isProjectGroupingSettings(options) ? undefined : options?.cards;
  const overridesKey = serializeGroupingOverrides(grouping.sidebarProjectGroupingOverrides);
  const hit = groupCache.get(projects);
  if (
    hit &&
    hit.mode === grouping.sidebarProjectGroupingMode &&
    hit.overridesKey === overridesKey &&
    hit.sortOrder === sortOrder &&
    (cards === undefined ? hit.cards === undefined : hit.cards?.deref() === cards)
  ) {
    return hit.groups;
  }
  const unsorted = hit && hit.mode === grouping.sidebarProjectGroupingMode && hit.overridesKey === overridesKey
    ? hit.canonical
    : buildSidebarProjectSnapshots({
        projects,
        settings: grouping,
        groupScratchProjects: true,
        primaryEnvironmentId: GOAT2_ENVIRONMENT_ID,
        resolveEnvironmentLabel: () => null,
      });
  // All orderings of the same groups use the same per-card matcher, including manual order.
  let matches = remoteGroupCache.get(unsorted);
  if (!matches) {
    matches = new Map();
    remoteGroupCache.set(unsorted, matches);
  }
  const matchForSort = (card: Goat2SidebarCard, candidates: ReadonlyArray<SidebarProjectSnapshot>) =>
    remoteCardGroupOf(card, candidates, grouping);
  const groups = sortProjectSnapshots(unsorted, cards, sortOrder, matchForSort);
  remoteGroupCache.set(groups, matches);
  groupCache.set(projects, {
    mode: grouping.sidebarProjectGroupingMode,
    overridesKey,
    canonical: unsorted,
    sortOrder,
    cards: cards === undefined ? undefined : new WeakRef(cards),
    groups,
  });
  return groups;
}

type SettledSortThread = { readonly id: string; readonly createdAt: string; readonly updatedAt: string };

/** The same fallbacks as the settled list; a missing timestamp remains negative infinity. */
export function settledSidebarTimestamp<T extends SettledSortThread>(
  thread: T, card: Goat2SidebarCard | undefined, sortOrder: SidebarThreadSortOrder,
): number {
  if (sortOrder === "created_at") {
    return toSortableTimestamp(card?.createdAt ?? undefined) ?? toSortableTimestamp(thread.createdAt) ??
      toSortableTimestamp(thread.updatedAt) ?? Number.NEGATIVE_INFINITY;
  }
  return toSortableTimestamp(card?.updatedAt ?? thread.updatedAt) ?? toSortableTimestamp(thread.updatedAt) ?? Number.NEGATIVE_INFINITY;
}

/** Deliberately return NaN for two missing timestamps, as the original comparator did. */
export function compareSettledSidebarThreads<T extends SettledSortThread>(a: T, at: number, b: T, bt: number): number {
  const diff = bt - at;
  if (diff !== 0) return diff;
  return b.updatedAt.localeCompare(a.updatedAt) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
}

/** Sorts settled rows, evaluating each timestamp only once. Optionally records keys for an incremental pass. */
export function sortSettledSidebarThreads<T extends SettledSortThread>(
  threads: T[], cardByKey: ReadonlyMap<string, Goat2SidebarCard>, keyOf: (thread: T) => string,
  sortOrder: SidebarThreadSortOrder, timestamps?: Map<string, number>,
): void {
  const decorated = threads.map((thread) => {
    const key = keyOf(thread);
    const timestamp = settledSidebarTimestamp(thread, cardByKey.get(key), sortOrder);
    timestamps?.set(key, timestamp);
    return { thread, timestamp };
  });
  decorated.sort((a, b) => compareSettledSidebarThreads(a.thread, a.timestamp, b.thread, b.timestamp));
  for (const [i, entry] of decorated.entries()) threads[i] = entry.thread;
}

/** The physical project keys (environment:project) a chosen scope covers; null = every project (v1 isInSidebarProjectScope). */
export function scopedProjectKeysOf(groups: ReadonlyArray<SidebarProjectSnapshot>, scopeKeys: ReadonlyArray<string>): ReadonlySet<string> | null {
  if (scopeKeys.length === 0) return null;
  const chosen = groups.filter((g) => scopeKeys.includes(g.projectKey));
  if (chosen.length === 0) return null;
  return new Set(chosen.flatMap((g) => g.memberProjectRefs.map((ref) => `${ref.environmentId}:${ref.projectId}`)));
}

/**
 * The chosen scope's keys plus the `environment:project` key of each thread on another machine that shows under a chosen
 * group (remoteCardGroupOf), so v1's scope check (isInSidebarProjectScope) keeps it. The same set when none does.
 */
export function remoteScopedProjectKeysOf<T extends { readonly environmentId: string; readonly projectId: string }>(
  scoped: ReadonlySet<string> | null,
  groups: ReadonlyArray<SidebarProjectSnapshot>,
  shells: ReadonlyArray<T>,
  cardByKey: ReadonlyMap<string, Goat2SidebarCard>,
  keyOf: (shell: T) => string,
  grouping: GroupingPolicyInput = "repository",
): ReadonlySet<string> | null {
  if (scoped === null) return null;
  let out: Set<string> | null = null;
  for (const shell of shells) {
    const card = cardByKey.get(keyOf(shell));
    if (!card?.machine) continue;
    const key = `${shell.environmentId}:${shell.projectId}`;
    if (scoped.has(key) || out?.has(key)) continue;
    const group = remoteCardGroupOf(card, groups, grouping);
    if (!group?.memberProjectRefs.some((ref) => scoped.has(`${ref.environmentId}:${ref.projectId}`))) continue;
    out ??= new Set(scoped);
    out.add(key);
  }
  return out ?? scoped;
}

/**
 * Per-thread scope admissions for local project-less cards (`!card.machine && card.projectId === null`)
 * whose workspace or confirmed `repositoryKey` belongs to a group inside `scoped`. Uses individual
 * thread keys rather than synthetic folder projectIds so unrelated project-less threads never collide.
 */
export function admittedLocalThreadKeysOf<T extends { readonly environmentId: string; readonly projectId: string }>(
  scoped: ReadonlySet<string> | null,
  groups: ReadonlyArray<SidebarProjectSnapshot>,
  shells: ReadonlyArray<T>,
  cardByKey: ReadonlyMap<string, Goat2SidebarCard>,
  keyOf: (shell: T) => string,
  grouping: GroupingPolicyInput = "repository",
): ReadonlySet<string> | null {
  if (scoped === null) return null;
  const scopedGroupKeys = new Set(
    groups
      .filter((group) =>
        group.memberProjectRefs.some((ref) => scoped.has(`${ref.environmentId}:${ref.projectId}`)),
      )
      .map((group) => group.projectKey),
  );
  if (scopedGroupKeys.size === 0) return null;
  // Resolve containment against ALL groups first so filtering by a project never reassigns a card
  // physically inside another project to the selected group via repositoryKey.
  const allLocalGroupRoots = groups.flatMap((group) =>
    [group, ...group.memberProjects]
      .filter((project) => project.environmentId === GOAT2_ENVIRONMENT_ID && project.workspaceRoot.trim().length > 0)
      .map((project) => ({ id: group.projectKey, workspaceRoot: project.workspaceRoot })),
  );
  let admitted: Set<string> | null = null;
  for (const shell of shells) {
    const k = keyOf(shell);
    const card = cardByKey.get(k);
    if (!card || card.machine || card.projectId != null) continue;
    const matched = localCardGroupOf(card, groups, allLocalGroupRoots, grouping);
    if (matched !== undefined && scopedGroupKeys.has(matched)) {
      admitted ??= new Set();
      admitted.add(k);
    }
  }
  return admitted;
}

/** The physical project IDs a chosen scope covers; undefined = all projects (v1 Sidebar.tsx:972-978). */
export function scopedProjectIdsOf(
  groups: ReadonlyArray<SidebarProjectSnapshot>,
  scopeKeys: ReadonlyArray<string>,
): ReadonlyArray<ProjectId> | undefined {
  if (scopeKeys.length === 0) return undefined;
  const chosen = groups.filter((g) => scopeKeys.includes(g.projectKey));
  if (chosen.length === 0) return undefined;
  return chosen.flatMap((g) => g.memberProjectRefs.map((ref) => ref.projectId));
}

/** The rows' project lookups (v1 Sidebar.tsx:649-658): each project, and the display name of the group it belongs to,
 * by `environmentId:projectId`. A row uses them as v1 does (Sidebar.tsx:2829-2836). */
export interface SidebarProjectLookup {
  readonly projectByKey: ReadonlyMap<string, EnvironmentProject>;
  readonly displayNameByKey: ReadonlyMap<string, string>;
}
const lookupCache = new WeakMap<ReadonlyArray<SidebarProjectSnapshot>, SidebarProjectLookup>();

export function sidebarProjectLookupOf(projects: ReadonlyArray<EnvironmentProject>, groups: ReadonlyArray<SidebarProjectSnapshot>): SidebarProjectLookup {
  const hit = lookupCache.get(groups);
  if (hit) return hit;
  const lookup: SidebarProjectLookup = {
    projectByKey: new Map(projects.map((project) => [`${project.environmentId}:${project.id}`, project] as const)),
    displayNameByKey: new Map(
      groups.flatMap((group) => group.memberProjects.map((project) => [`${project.environmentId}:${project.id}`, group.displayName] as const)),
    ),
  };
  lookupCache.set(groups, lookup);
  return lookup;
}

/** A row's project (v1 Sidebar.tsx:2829-2836), keyed by the card's own `projectId`. A card without one is never matched
 * to a host project (its shell's folder-name stand-in could equal a project id) and keeps `fallback`: the folder name. */
export function rowProjectOf<P>(
  lookup: SidebarProjectLookup,
  environmentId: string,
  projectId: string | null,
  fallback: { readonly project: P; readonly projectDisplayName: string | null },
): { readonly project: EnvironmentProject | P; readonly projectDisplayName: string | null } {
  if (projectId === null) return fallback;
  const key = `${environmentId}:${projectId}`;
  return {
    project: lookup.projectByKey.get(key) ?? fallback.project,
    projectDisplayName: lookup.displayNameByKey.get(key) ?? fallback.projectDisplayName,
  };
}
