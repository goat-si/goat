// Which project a sidebar thread shows under, and the order of the projects (moved out of ThreadSidebarProjectsView).
// The phones run the same rule: crates/goat2-client-core/src/domains/project_sections, held to this one by
// projectSectionsGolden.test.ts.
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { SidebarProjectGroupingMode, SidebarThreadSortOrder } from "@goat2/contracts/settings";
import { cardFolderOf, folderPlacementOf, trimFolder } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { derivePhysicalProjectKeyFromPath, deriveProjectGroupingOverrideKey, type ProjectGroupingSettings } from "../logicalProject.ts";
import type { SidebarProjectSnapshot } from "../sidebarProjectGrouping.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import {
  cardGroupingResolutionOf,
  cardPhysicalPathsOf,
  folderBucketsOf,
  type FolderMember,
  type ProjectFolderBucket,
} from "./projectFolderBuckets.ts";
import { localCardGroupOf, remoteCardGroupOf, sortSettledSidebarThreads } from "./sidebarProjects.ts";

export interface ProjectBucketsInput {
  readonly roots: ReadonlyArray<EnvironmentThreadShell>;
  /** In the order they are listed (sidebarProjectGroupsOf). */
  readonly projectGroups: ReadonlyArray<SidebarProjectSnapshot>;
  readonly scopedKeys: ReadonlySet<string> | null;
  readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
  readonly grouping?: ProjectGroupingSettings | undefined;
  readonly groupingMode: SidebarProjectGroupingMode;
  readonly sortOrder: SidebarThreadSortOrder;
  readonly noProjectLabel: string;
  /** Pinned and snoozed threads have their own rows and are in no bucket. */
  readonly pinnedKeys: ReadonlySet<string>;
  readonly snoozedKeys: ReadonlySet<string>;
  readonly isSnoozed: (thread: EnvironmentThreadShell, key: string, card: Goat2SidebarCard | undefined) => boolean;
}

/** The projects of the sidebar in order, each with its threads in order, and the snoozed roots not in `snoozedKeys`. */
export function projectBucketsOf({
  roots, projectGroups, scopedKeys, cardByKey, keyOf, grouping, groupingMode, sortOrder, noProjectLabel,
  pinnedKeys, snoozedKeys, isSnoozed,
}: ProjectBucketsInput): {
  readonly orderedBuckets: ProjectFolderBucket[];
  readonly derivedSnoozed: EnvironmentThreadShell[];
} {
  const snoozedKeySet = new Set(snoozedKeys);
  const derivedSnoozed: EnvironmentThreadShell[] = [];

  const groupKeyByMemberRef = new Map<string, string>();
  const memberRootByRef = new Map<string, string>();
  const bucketsByKey = new Map<string, ProjectFolderBucket>();
  const bucketOverrideKeySets = new Map<string, Set<string>>();

  for (const group of projectGroups) {
    const inScope =
      scopedKeys === null ||
      group.memberProjectRefs.some((ref) => scopedKeys.has(`${ref.environmentId}:${ref.projectId}`));
    if (!inScope) continue;
    const primaryRef = group.memberProjectRefs[0] ?? null;
    const primaryProjectId = primaryRef ? String(primaryRef.projectId) : String(group.id);
    const workspaceRoot = group.workspaceRoot?.trim() ? group.workspaceRoot : null;
    const overrides = grouping?.sidebarProjectGroupingOverrides ?? {};
    const groupOverrideKeys = new Set(
      [group, ...group.memberProjects]
        .filter((member) => member.workspaceRoot.trim().length > 0)
        .map((member) => deriveProjectGroupingOverrideKey(member)),
    );
    bucketOverrideKeySets.set(group.projectKey, groupOverrideKeys);
    const isSeparatedOverride =
      group.repositoryIdentity != null &&
      groupOverrideKeys.size > 0 &&
      [...groupOverrideKeys].every((key) => overrides[key] === "separate");
    bucketsByKey.set(group.projectKey, {
      key: group.projectKey,
      displayName: group.displayName,
      groupedProjectCount: group.groupedProjectCount,
      primaryProjectRef: primaryRef,
      primaryProjectId,
      workspaceRoot,
      project: group,
      threads: [],
      localProjectIds: group.memberProjectRefs.filter((ref) => ref.environmentId === GOAT2_ENVIRONMENT_ID).map((ref) => String(ref.projectId)),
      overrideKeys: [...groupOverrideKeys],
      hasRepositoryIdentity: group.repositoryIdentity != null,
      isSeparatedOverride,
    });
    for (const ref of group.memberProjectRefs) {
      groupKeyByMemberRef.set(`${ref.environmentId}:${ref.projectId}`, group.projectKey);
    }
    for (const member of [group, ...group.memberProjects]) {
      if (member.workspaceRoot.trim().length > 0) {
        memberRootByRef.set(`${member.environmentId}:${member.id}`, trimFolder(member.workspaceRoot));
      }
    }
  }

  const noProjectThreads: EnvironmentThreadShell[] = [];
  const folderMembers: FolderMember[] = [];
  // This machine's project roots across ALL groups (not only scoped ones), so selecting a project filter never
  // changes which group owns a card or re-routes another project's card into a selected same-repo group.
  const allLocalGroupRoots = projectGroups.flatMap((group) =>
    [group, ...group.memberProjects]
      .filter((project) => project.environmentId === GOAT2_ENVIRONMENT_ID && project.workspaceRoot.trim().length > 0)
      .map((project) => ({ id: group.projectKey, workspaceRoot: project.workspaceRoot })),
  );

  for (const thread of roots) {
    const key = keyOf(thread);
    const card = cardByKey.get(key);
    const snoozed = isSnoozed(thread, key, card);
    if (snoozed) {
      if (!snoozedKeySet.has(key)) {
        snoozedKeySet.add(key);
        derivedSnoozed.push(thread);
      }
      continue;
    }
    if (pinnedKeys.has(key) || thread.pinnedAt != null || card?.pinnedAt != null) continue;
    // A thread on another machine shows under the project here it works in (remoteCardGroupOf), and a local
    // project-less thread joins via workspace containment or confirmed repositoryKey (localCardGroupOf).
    // A local card with `projectId` whose distinct linked worktree has an explicit `separate` override splits
    // out into its own physical folder bucket instead of staying attached to the registered project bucket.
    const matchedGroupKey = (() => {
      if (card?.machine) return remoteCardGroupOf(card, projectGroups, grouping)?.projectKey;
      if (card?.projectId != null) {
        const refKey = `${thread.environmentId}:${card.projectId}`;
        const primaryPhysical = cardPhysicalPathsOf(card)[0];
        const registeredRoot = memberRootByRef.get(refKey);
        if (primaryPhysical && registeredRoot && primaryPhysical !== registeredRoot) {
          const res = cardGroupingResolutionOf(GOAT2_ENVIRONMENT_ID, [primaryPhysical], grouping);
          if (res.overridden && res.mode === "separate") return undefined;
        }
        return groupKeyByMemberRef.get(refKey);
      }
      return card ? localCardGroupOf(card, projectGroups, allLocalGroupRoots, grouping) : undefined;
    })();
    if (matchedGroupKey !== undefined) {
      const matchedBucket = bucketsByKey.get(matchedGroupKey);
      if (matchedBucket !== undefined) {
        matchedBucket.threads.push(thread);
        if (card) {
          const overrideSet = bucketOverrideKeySets.get(matchedGroupKey);
          const primaryPhysical = cardPhysicalPathsOf(card)[0];
          if (overrideSet && primaryPhysical) {
            const envId = card.machine?.nodeId.trim() || GOAT2_ENVIRONMENT_ID;
            const physicalKey = derivePhysicalProjectKeyFromPath(envId, trimFolder(primaryPhysical));
            if (!overrideSet.has(physicalKey)) {
              overrideSet.add(physicalKey);
              const overrides = grouping?.sidebarProjectGroupingOverrides ?? {};
              const overrideKeys = [...overrideSet];
              bucketsByKey.set(matchedGroupKey, {
                ...matchedBucket,
                overrideKeys,
                isSeparatedOverride:
                  matchedBucket.hasRepositoryIdentity === true &&
                  overrideKeys.length > 0 &&
                  overrideKeys.every((overrideKey) => overrides[overrideKey] === "separate"),
              });
            }
          }
        }
      }
      continue;
    }
    // A thread without a project here: under its repository across machines (when grouped by repository) or its
    // checkout folder, or in "No project" outside every repository (@goat2/contracts-rs folderPlacement.ts).
    const placement = card ? folderPlacementOf(card) : ({ kind: "none" } as const);
    if (placement.kind === "none") {
      noProjectThreads.push(thread);
      continue;
    }
    const machine = card?.machine?.nodeId.trim() ? card.machine : null;
    folderMembers.push({
      thread,
      scope: machine?.nodeId ?? "",
      machineName: machine ? machine.name.trim() || machine.nodeId : undefined,
      repositoryKey: card?.repositoryKey?.trim() || null,
      rootCommitSha: card?.rootCommitSha?.trim() || null,
      root: placement.root,
      cardFolder: card ? cardFolderOf(card) : undefined,
      physicalPaths: card ? cardPhysicalPathsOf(card) : undefined,
      title: placement.title,
      exact: placement.exact,
    });
  }
  const fallbackBuckets: ProjectFolderBucket[] = folderBucketsOf(folderMembers, { grouping, groupingMode });
  if (noProjectThreads.length > 0) {
    fallbackBuckets.push({
      key: "folder:none",
      displayName: noProjectLabel,
      groupedProjectCount: 1,
      primaryProjectRef: null,
      primaryProjectId: null,
      workspaceRoot: null,
      threads: noProjectThreads,
    });
  }

  const orderedBuckets: ProjectFolderBucket[] = [
    ...bucketsByKey.values(),
    // Folder buckets by name, a machine's own before other machines'; "No project" last, as GOAT 1 lists Scratch.
    ...fallbackBuckets.sort(
      (a, b) =>
        Number(a.key === "folder:none") - Number(b.key === "folder:none") ||
        a.displayName.localeCompare(b.displayName) ||
        (a.machineName ?? "").localeCompare(b.machineName ?? "") ||
        (a.pathHint ?? "").localeCompare(b.pathHint ?? ""),
    ),
  ];

  for (const bucket of orderedBuckets) {
    sortSettledSidebarThreads(bucket.threads, cardByKey, keyOf, sortOrder);
  }
  return { orderedBuckets, derivedSnoozed };
}
