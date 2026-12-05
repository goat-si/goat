// GOAT 2 seam (lane F): the host's projects (subscribe_projects) as v1's project snapshots for the thread sidebar's
// project scope (v1 hooks/useSidebarProjectGroups.ts:33-39 builds them with buildSidebarProjectSnapshots).
// The wire project is v1's project shell (OrchestrationProjectShell), but GOAT 2 keeps enum values it does not know
// (crates/goat2-contracts/src/project.rs: script icons, env modes), which wireProject normalizes for v1's schema.
// Each project is decoded on its own and one v1 cannot read is left out and logged, so one
// newer project never empties the sidebar.
import type { EnvironmentProject } from "@goat/client-runtime/state/models";
import {
  DEFAULT_CLIENT_SETTINGS,
  type SidebarProjectGroupingMode,
  type SidebarProjectSortOrder,
  type SidebarThreadSortOrder,
} from "@goat/contracts/settings";
import { OrchestrationProjectShell, repositoryGroupingKeyOf, type ProjectId, type RepositoryIdentity } from "@goat/contracts";
import { getThreadSortTimestamp, toSortableTimestamp, type ThreadSortInput } from "@goat/client-runtime/state/thread-sort";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type { Project as WireProject } from "@goat2/contracts-rs";
import type { ProjectGroupingSettings } from "../../../logicalProject";
import { buildSidebarProjectSnapshots, type SidebarProjectSnapshot } from "../../../sidebarProjectGrouping";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import type { Goat2SidebarCard } from "./cardShell";
import { normalizeWireProject } from "../wireProject";
import { remoteCardMatch, type RemoteMatchMember } from "../remoteProject.ts";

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

type CardWithTimestamps = Goat2SidebarCard & {
  readonly createdAt?: string | null | undefined;
  readonly latestUserMessageAt?: string | null | undefined;
};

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
  readonly cards: Readonly<Record<string, Goat2SidebarCard>> | undefined;
  readonly groups: SidebarProjectSnapshot[];
}

const groupCache = new WeakMap<ReadonlyArray<EnvironmentProject>, GroupCacheEntry>();

/** Per group list, per card object: the group a thread on another machine sits under (remoteProject.ts). */
const remoteGroupCache = new WeakMap<ReadonlyArray<SidebarProjectSnapshot>, WeakMap<object, SidebarProjectSnapshot | null>>();

/**
 * The project group a thread on another machine belongs to here (No project left out): the group of the card's
 * repository key, else the one whose folder its repository folder names (remoteProject.ts; GOAT 1 merges a machine's
 * project into the group by repository identity, projectGrouping.ts:120-167). Null for a thread on this machine.
 */
export function remoteCardGroupOf(
  card: Goat2SidebarCard,
  groups: ReadonlyArray<SidebarProjectSnapshot>,
): SidebarProjectSnapshot | null {
  if (!card.machine) return null;
  let byCard = remoteGroupCache.get(groups);
  if (byCard === undefined) {
    byCard = new WeakMap();
    remoteGroupCache.set(groups, byCard);
  }
  const hit = byCard.get(card);
  if (hit !== undefined) return hit;
  const group = remoteCardMatch(
    card,
    groups.filter((candidate) => !candidate.isScratch),
    groupMembers,
  );
  byCard.set(card, group);
  return group;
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

function sortProjectSnapshots(
  projects: readonly SidebarProjectSnapshot[],
  cards: Readonly<Record<string, Goat2SidebarCard>> | undefined,
  sortOrder: SidebarProjectSortOrder,
): SidebarProjectSnapshot[] {
  if (sortOrder === "manual") return [...projects];
  const groupKeyByProjectRef = new Map<string, string>(
    projects.flatMap((project) =>
      project.memberProjectRefs.map(
        (ref) => [`${ref.environmentId}\0${ref.projectId}`, project.projectKey] as const,
      ),
    ),
  );
  const threadsByProjectKey = new Map<string, ThreadSortInput[]>();
  if (cards) {
    for (const rawCard of Object.values(cards)) {
      const card = rawCard as CardWithTimestamps;
      if (card.kind === "bot" || card.archivedAt !== null || card.sideChatOf) continue;
      // A thread on another machine counts for the group it shows under (remoteCardGroupOf).
      const key = card.machine
        ? remoteCardGroupOf(card, projects)?.projectKey
        : card.projectId === null
          ? undefined
          : groupKeyByProjectRef.get(`${GOAT2_ENVIRONMENT_ID}\0${card.projectId}`);
      if (!key) continue;
      const entry: ThreadSortInput = {
        createdAt: card.createdAt ?? card.updatedAt,
        updatedAt: card.updatedAt,
        latestUserMessageAt: card.latestUserMessageAt ?? null,
      };
      const existing = threadsByProjectKey.get(key);
      if (existing) existing.push(entry);
      else threadsByProjectKey.set(key, [entry]);
    }
  }
  const timestampOf = (project: SidebarProjectSnapshot): number => {
    const projectThreads = threadsByProjectKey.get(project.projectKey) ?? [];
    if (projectThreads.length > 0) {
      return projectThreads.reduce(
        (latest, thread) => Math.max(latest, getThreadSortTimestamp(thread, sortOrder)),
        Number.NEGATIVE_INFINITY,
      );
    }
    if (sortOrder === "created_at") {
      return toSortableTimestamp(project.createdAt) ?? Number.NEGATIVE_INFINITY;
    }
    return toSortableTimestamp(project.updatedAt ?? project.createdAt) ?? Number.NEGATIVE_INFINITY;
  };
  return projects
    .map((project) => ({ project, timestamp: timestampOf(project) }))
    .sort((left, right) => {
      const byTimestamp =
        right.timestamp === left.timestamp ? 0 : right.timestamp > left.timestamp ? 1 : -1;
      return (
        byTimestamp ||
        left.project.title.localeCompare(right.project.title) ||
        left.project.projectKey.localeCompare(right.project.projectKey)
      );
    })
    .map(({ project }) => project);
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
  const cards = isProjectGroupingSettings(options) ? undefined : options?.cards;
  const overridesKey = serializeGroupingOverrides(grouping.sidebarProjectGroupingOverrides);
  const hit = groupCache.get(projects);
  if (
    hit &&
    hit.mode === grouping.sidebarProjectGroupingMode &&
    hit.overridesKey === overridesKey &&
    hit.sortOrder === sortOrder &&
    hit.cards === cards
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
    matches = new WeakMap();
    remoteGroupCache.set(unsorted, matches);
  }
  const groups = sortProjectSnapshots(unsorted, cards, sortOrder);
  remoteGroupCache.set(groups, matches);
  groupCache.set(projects, {
    mode: grouping.sidebarProjectGroupingMode,
    overridesKey,
    canonical: unsorted,
    sortOrder,
    cards,
    groups,
  });
  return groups;
}

/** Sorts settled sidebar threads honoring Settings > General `sidebarThreadSortOrder` ("updated_at" | "created_at"). */
export function sortSettledSidebarThreads<T extends { readonly id: string; readonly createdAt: string; readonly updatedAt: string }>(
  threads: T[],
  cardByKey: ReadonlyMap<string, Goat2SidebarCard>,
  keyOf: (thread: T) => string,
  sortOrder: SidebarThreadSortOrder,
): void {
  const timestampOf = (thread: T): number => {
    const card = cardByKey.get(keyOf(thread)) as CardWithTimestamps | undefined;
    if (sortOrder === "created_at") {
      return (
        toSortableTimestamp(card?.createdAt ?? undefined) ??
        toSortableTimestamp(thread.createdAt) ??
        toSortableTimestamp(thread.updatedAt) ??
        Number.NEGATIVE_INFINITY
      );
    }
    return (
      toSortableTimestamp(card?.updatedAt ?? thread.updatedAt) ??
      toSortableTimestamp(thread.updatedAt) ??
      Number.NEGATIVE_INFINITY
    );
  };
  threads.sort((a, b) => {
    const diff = timestampOf(b) - timestampOf(a);
    if (diff !== 0) return diff;
    return b.updatedAt.localeCompare(a.updatedAt) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
  });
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
): ReadonlySet<string> | null {
  if (scoped === null) return null;
  let out: Set<string> | null = null;
  for (const shell of shells) {
    const card = cardByKey.get(keyOf(shell));
    if (!card?.machine) continue;
    const key = `${shell.environmentId}:${shell.projectId}`;
    if (scoped.has(key) || out?.has(key)) continue;
    const group = remoteCardGroupOf(card, groups);
    if (!group?.memberProjectRefs.some((ref) => scoped.has(`${ref.environmentId}:${ref.projectId}`))) continue;
    out ??= new Set(scoped);
    out.add(key);
  }
  return out ?? scoped;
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
