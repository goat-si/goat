// Runs one case of project-sections.json through the sidebar's own functions.
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { Project } from "@goat2/contracts-rs";
import { EnvironmentId, type RepositoryIdentity } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import type { Goat2SidebarCard } from "../cardShell.ts";
import { projectBucketsOf } from "../projectBuckets.ts";
import { environmentProjectsOf, sidebarProjectGroupsOf } from "../sidebarProjects.ts";
import { makeCard } from "./projectViewFixtures.ts";

export interface SectionVector {
  readonly name: string;
  readonly machines: ReadonlyArray<{ readonly nodeId: string; readonly name: string }>;
  /** nodeId null is the paired host. */
  readonly projects: ReadonlyArray<{
    readonly nodeId: string | null;
    readonly id: string;
    readonly title: string;
    readonly hasCustomTitle?: boolean;
    readonly workspaceRoot: string;
    readonly repositoryIdentity?: Partial<RepositoryIdentity>;
    readonly createdAt: string;
    readonly updatedAt: string;
  }>;
  readonly threads: ReadonlyArray<{
    readonly id: string;
    readonly nodeId: string | null;
    readonly projectId: string | null;
    readonly workspaceRoot?: string;
    readonly cwd: string;
    readonly worktreePath?: string;
    /** Absent when the machine did not say, mainRoot null outside every repository. */
    readonly checkout?: { readonly mainRoot: string | null };
    readonly repositoryKey?: string;
    readonly rootCommitSha?: string;
    readonly pinned?: boolean;
    readonly snoozed?: boolean;
    readonly createdAt: string | null;
    readonly updatedAt: string;
    readonly latestUserMessageAt?: string;
  }>;
}

type Order = "updated_at" | "created_at";

const environmentOf = (nodeId: string | null) => nodeId === null ? GOAT2_ENVIRONMENT_ID : EnvironmentId.make(nodeId);

function wireProject({ nodeId: _nodeId, repositoryIdentity, ...project }: SectionVector["projects"][number]): Project {
  return {
    defaultModelSelection: null, scripts: [], deletedAt: null, ...project,
    ...(repositoryIdentity ? { repositoryIdentity: {
      locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${repositoryIdentity.canonicalKey}.git` },
      ...repositoryIdentity,
    } } : {}),
  } as unknown as Project;
}

export function sectionsOnWeb(vector: SectionVector, projectOrder: Order, threadOrder: Order) {
  const { machines, projects, threads } = vector;
  const grouping = { sidebarProjectGroupingMode: "repository" as const, sidebarProjectGroupingOverrides: {} };
  const environmentProjects = projects.flatMap((project) =>
    environmentProjectsOf([wireProject(project)]).map((decoded) => ({ ...decoded, environmentId: environmentOf(project.nodeId) })));
  if (environmentProjects.length !== projects.length) throw new Error(`${vector.name}: a project does not decode`);
  const cards: Record<string, Goat2SidebarCard> = Object.fromEntries(threads.map((thread) => [thread.id, makeCard(thread.id, {
    projectId: thread.projectId,
    ...(thread.nodeId === null ? {} : {
      machine: { nodeId: thread.nodeId, name: machines.find((machine) => machine.nodeId === thread.nodeId)?.name ?? "" },
    }),
    engine: { ...makeCard("").engine, cwd: thread.cwd },
    workspace: { preparation: null, root: thread.workspaceRoot, worktreePath: thread.worktreePath },
    ...(thread.checkout === undefined ? {} : { checkout: thread.checkout }),
    ...(thread.repositoryKey === undefined ? {} : { repositoryKey: thread.repositoryKey }),
    ...(thread.rootCommitSha === undefined ? {} : { rootCommitSha: thread.rootCommitSha }),
    ...(thread.pinned ? { pinnedAt: thread.updatedAt } : {}),
    createdAt: thread.createdAt,
    updatedAt: thread.updatedAt,
    latestUserMessageAt: thread.latestUserMessageAt,
  } as Partial<Goat2SidebarCard>)]));
  const roots = threads.map((thread) => ({
    id: thread.id, environmentId: environmentOf(thread.nodeId), createdAt: thread.createdAt ?? "", updatedAt: thread.updatedAt,
  }) as unknown as EnvironmentThreadShell);
  const snoozed = new Set(threads.filter((thread) => thread.snoozed).map((thread) => thread.id));
  const groups = sidebarProjectGroupsOf(environmentProjects, { grouping, sortOrder: projectOrder, cards });
  const { orderedBuckets } = projectBucketsOf({
    roots,
    projectGroups: groups,
    scopedKeys: null,
    cardByKey: new Map(Object.entries(cards)),
    keyOf: (thread) => String(thread.id),
    grouping,
    groupingMode: "repository",
    sortOrder: threadOrder,
    noProjectLabel: "",
    pinnedKeys: new Set(),
    snoozedKeys: new Set(),
    isSnoozed: (_thread, key) => snoozed.has(key),
  });
  const groupByKey = new Map(groups.map((group) => [group.projectKey, group]));
  return orderedBuckets.map((bucket) => ({
    key: bucket.key,
    kind: groupByKey.has(bucket.key) ? "project" : bucket.key === "folder:none" ? "noProject" : "folder",
    label: bucket.displayName,
    machineName: bucket.machineName ?? null,
    pathHint: bucket.pathHint ?? null,
    projects: (groupByKey.get(bucket.key)?.memberProjectRefs ?? []).map((ref) =>
      ({ nodeId: ref.environmentId === GOAT2_ENVIRONMENT_ID ? null : String(ref.environmentId), id: String(ref.projectId) })),
    threads: bucket.threads.map((thread) => String(thread.id)),
  }));
}
