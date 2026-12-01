// GOAT 2 seam (lane F): the host's projects (subscribe_projects) as v1's project snapshots for the thread sidebar's
// project scope (v1 hooks/useSidebarProjectGroups.ts:33-39 builds them with buildSidebarProjectSnapshots).
// The wire project is v1's project shell (OrchestrationProjectShell), but GOAT 2 keeps enum values it does not know
// (crates/goat2-contracts/src/project.rs: script icons, env modes), which v1's schema refuses. Each project is decoded on
// its own and one v1 cannot read is left out and logged (as the timeline does with an item v1 cannot decode), so one
// newer project never empties the sidebar.
import type { EnvironmentProject } from "@goat/client-runtime/state/models";
import { DEFAULT_CLIENT_SETTINGS } from "@goat/contracts/settings";
import { OrchestrationProjectShell, type ProjectId } from "@goat/contracts";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type { Project as WireProject } from "@goat2/contracts-rs";
import { buildSidebarProjectSnapshots, type SidebarProjectSnapshot } from "../../../sidebarProjectGrouping";
import { GOAT2_ENVIRONMENT_ID } from "../environment";

const decodeProject = Schema.decodeUnknownOption(Schema.toCodecJson(OrchestrationProjectShell));
const projectCache = new WeakMap<ReadonlyArray<WireProject>, ReadonlyArray<EnvironmentProject>>();

/** The wire allows a null ModelSelection.options (goat2 e7c23c1, "null like absent"); v1's schema only takes it absent. */
function withoutNullOptions(project: WireProject): WireProject {
  const selection = project.defaultModelSelection;
  if (selection?.options !== null || !selection) return project;
  const { options: _null, ...rest } = selection;
  return { ...project, defaultModelSelection: rest };
}

/** The host's projects as v1 EnvironmentProjects; archived and deleted ones left out, ones v1 cannot decode skipped. */
export function environmentProjectsOf(projects: ReadonlyArray<WireProject>): ReadonlyArray<EnvironmentProject> {
  const hit = projectCache.get(projects);
  if (hit) return hit;
  const out: EnvironmentProject[] = [];
  for (const project of projects) {
    if (project.archivedAt || project.deletedAt) continue;
    const decoded = decodeProject(withoutNullOptions(project));
    if (Option.isNone(decoded)) {
      console.error("v1 sidebar: a project v1 cannot decode", { projectId: project.id });
      continue;
    }
    out.push({ ...decoded.value, environmentId: GOAT2_ENVIRONMENT_ID });
  }
  projectCache.set(projects, out);
  return out;
}

const SETTINGS = {
  sidebarProjectGroupingMode: DEFAULT_CLIENT_SETTINGS.sidebarProjectGroupingMode,
  sidebarProjectGroupingOverrides: DEFAULT_CLIENT_SETTINGS.sidebarProjectGroupingOverrides,
};
const groupCache = new WeakMap<ReadonlyArray<EnvironmentProject>, SidebarProjectSnapshot[]>();

/** v1 useSidebarProjectGroups for GOAT 2's one environment (default grouping settings, scratch projects grouped). */
export function sidebarProjectGroupsOf(projects: ReadonlyArray<EnvironmentProject>): SidebarProjectSnapshot[] {
  const hit = groupCache.get(projects);
  if (hit) return hit;
  const groups = buildSidebarProjectSnapshots({ projects, settings: SETTINGS, groupScratchProjects: true, primaryEnvironmentId: GOAT2_ENVIRONMENT_ID, resolveEnvironmentLabel: () => null });
  groupCache.set(projects, groups);
  return groups;
}

/** The physical project keys (environment:project) a chosen scope covers; null = every project (v1 isInSidebarProjectScope). */
export function scopedProjectKeysOf(groups: ReadonlyArray<SidebarProjectSnapshot>, scopeKeys: ReadonlyArray<string>): ReadonlySet<string> | null {
  if (scopeKeys.length === 0) return null;
  const chosen = groups.filter((g) => scopeKeys.includes(g.projectKey));
  if (chosen.length === 0) return null;
  return new Set(chosen.flatMap((g) => g.memberProjectRefs.map((ref) => `${ref.environmentId}:${ref.projectId}`)));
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
