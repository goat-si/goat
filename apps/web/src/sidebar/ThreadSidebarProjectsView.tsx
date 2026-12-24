// Projects view for ThreadSidebarList.
// Renders Pinned threads, collapsible project/repository folder groups (always surfacing running &
// needs-you threads even when collapsed or beyond previewCount), a single folded "Snoozed · N" row,
// per-project "+" new-thread and overflow actions, a "Projects" row whose one button collapses or expands every
// visible project at once (shown from two projects up), and an "Add project" CTA.
import { useEffect, useState, type MouseEvent, type ReactNode } from "react";
import type { ContextMenuItem } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { sortPinnedThreadsByOrderKey } from "@goat2/client/thread-sort";
import { FillWindow, PageControls, pageScope, pageWindow, threadScope, useProjectBudgets } from "./sidebarPaging.tsx";
import type { ProjectCardPager, ProjectPageState } from "@goat2/client";
import type { SidebarProjectGroupingMode, SidebarThreadSortOrder } from "@goat2/contracts/settings";
import { cardSnoozed } from "../host/cardSnooze.ts";
import { useWebT } from "../i18n/index.ts";
import { openCommandPalette } from "../commandPaletteBus.ts";
import { ProjectFavicon } from "../components/ProjectFavicon.tsx";
import {
  ChevronRightIcon,
  ChevronsDownUpIcon,
  ChevronsUpDownIcon,
  EllipsisIcon,
  FolderIcon,
  FolderPlusIcon,
  MoonIcon,
  PlusIcon,
} from "../components/solar/index.tsx";
import { EmptyState } from "../components/ui/empty.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip.tsx";
import type { SidebarSection } from "../components/Sidebar.logic.ts";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import type { SidebarProjectSnapshot } from "../sidebarProjectGrouping.ts";
import { derivePhysicalProjectKeyFromPath, deriveProjectGroupingOverrideKey, type ProjectGroupingSettings } from "../logicalProject.ts";
import { updateClientSettings, useClientSettings } from "../hooks/useSettings.ts";
import { beginNewThreadDraft, newThreadDraftSession, targetNewThread, targetNewThreadRemoteGroup } from "../newThreadDraft.ts";
import { currentPalettePort } from "../palette/palettePort.ts";
import { cardFolderOf, folderPlacementOf, trimFolder } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { localCardGroupOf, remoteCardGroupOf, sortSettledSidebarThreads } from "./sidebarProjects.ts";
import { setThreadSidebarScopeKeys } from "./ThreadSidebarHeader.tsx";
import { copySidebarText } from "./threadMenu.ts";
import { SidebarProjectArtifacts } from "./SidebarProjectArtifacts.tsx";
import type { ArtifactsFeed } from "../host/artifacts.ts";
import type { ThreadGroup } from "@goat2/contracts-rs";
import { projectSections } from "../features/orchestration/index.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { useTopSections } from "./topSections.ts";
import { setPendingTopSection } from "./newThreadSection.ts";
import type { ShortcutActions } from "./TopSectionList.tsx";
import { DeferredTopSectionList, DeferredThreadGroupSections } from "../orchestration/lazy.ts";
import type { SectionCommandPort } from "../orchestration/sectionMenu.ts";
import {
  bucketArtifacts,
  bucketCollapsed,
  cardGroupingResolutionOf,
  cardPhysicalPathsOf,
  expandBucket,
  folderBucketsOf,
  type FolderMember,
  type ProjectFolderBucket,
} from "./projectFolderBuckets.ts";
import {
  bucketPhysicalOverrideKeys,
  buildGroupingOverridePatch,
  resolveGroupNewThreadTarget,
} from "./groupTargetMemory.ts";

const COLLAPSED_PROJECTS_STORAGE_KEY = "goat2:sidebar:collapsed-projects";

function readCollapsedProjects(): ReadonlySet<string> | null {
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") return null;
    const raw = window.localStorage.getItem(COLLAPSED_PROJECTS_STORAGE_KEY);
    if (!raw) return null;
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return null;
    return new Set(parsed.filter((item): item is string => typeof item === "string"));
  } catch {
    return null;
  }
}

function writeCollapsedProjects(collapsed: ReadonlySet<string>, largeList: boolean): void {
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") return;
    if (collapsed.size === 0 && !largeList) {
      window.localStorage.removeItem(COLLAPSED_PROJECTS_STORAGE_KEY);
    } else {
      window.localStorage.setItem(COLLAPSED_PROJECTS_STORAGE_KEY, JSON.stringify([...collapsed]));
    }
  } catch {
    // Ignore storage failures in private browsing or restricted contexts.
  }
}

function wakeMsOf(thread: Pick<EnvironmentThreadShell, "snoozedUntil">): number {
  const parsed = thread.snoozedUntil == null ? Number.NaN : Date.parse(thread.snoozedUntil);
  return Number.isFinite(parsed) ? parsed : Number.POSITIVE_INFINITY;
}

type ProjectOverflowActionId =
  | "new-thread"
  | "toggle-filter"
  | "project-settings"
  | "copy-path"
  | "keep-separate"
  | "group-by-repo"
  | "reset-grouping";

function isUrgentProjectThread(
  key: string,
  card: Goat2SidebarCard | undefined,
  urgentKeys: ReadonlySet<string> | undefined,
): boolean {
  if (urgentKeys?.has(key)) return true;
  if (!card) return false;
  const isFenced = card.fenced != null || card.workspace?.preparation === "failed";
  if (isFenced) return false;
  return (
    card.status === "running" ||
    card.status === "queued" ||
    card.status === "needs_you" ||
    card.needsYou !== null
  );
}

export interface ThreadSidebarProjectsViewProps {
  readonly grouping?: ProjectGroupingSettings | undefined;
  readonly groupingMode?: SidebarProjectGroupingMode | undefined;
  readonly pager?: ProjectCardPager | undefined;
  readonly pages?: readonly ProjectPageState[];
  readonly budgets?: ReturnType<typeof useProjectBudgets>;
  readonly shortcuts?: ShortcutActions;
  readonly shortcutThreads?: readonly EnvironmentThreadShell[];
  readonly roots: ReadonlyArray<EnvironmentThreadShell>;
  readonly pinnedRows: ReadonlyArray<EnvironmentThreadShell>;
  readonly snoozedRows?: ReadonlyArray<EnvironmentThreadShell> | undefined;
  readonly snoozedOpen?: boolean | undefined;
  readonly onSnoozedOpenChange?: ((open: boolean) => void) | undefined;
  readonly urgentKeys?: ReadonlySet<string> | undefined;
  readonly projectGroups: ReadonlyArray<SidebarProjectSnapshot>;
  readonly scopedKeys: ReadonlySet<string> | null;
  readonly activeScopeKeys?: ReadonlyArray<string> | undefined;
  readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  readonly activeRootKey: string | null;
  readonly sidebarThreadSortOrder: SidebarThreadSortOrder;
  readonly nowMs?: number | undefined;
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
  readonly sectionOf: (thread: EnvironmentThreadShell) => SidebarSection;
  readonly renderRow: (thread: EnvironmentThreadShell, section: SidebarSection, parentKey?: string) => ReactNode;
  readonly onNewThreadInProject?: ((projectId: string | null, logicalProjectKey: string) => void) | undefined;
  readonly onOpenProjectSettings?: ((projectId: string | null) => void) | undefined;
  readonly onAddProject?: (() => void) | undefined;
  readonly onSetScopeKeys?: ((keys: ReadonlyArray<string>) => void) | undefined;
  readonly onError?: ((message: string) => void) | undefined;
  /** GOAT Artifacts P1-D: the artifacts feed (null: the host has none) and the thread whose panel opens one. */
  readonly artifactFeed?: ArtifactsFeed | null | undefined;
  readonly activeThreadId?: string | null | undefined;
  /** P15-6 (#5498): the host's thread groups, shown as named, collapsible sections inside a project; null: none kept. */
  readonly threadGroups?: ReadonlyArray<ThreadGroup> | null | undefined;
  readonly orchestration?: SectionCommandPort | null | undefined;
  readonly onOpenBoard?: ((groupId: string) => void) | undefined;
}

export function ThreadSidebarProjectsView({
  grouping,
  groupingMode: groupingModeProp,
  pager, pages = [], budgets,
  roots, shortcuts, shortcutThreads,
  pinnedRows,
  snoozedRows: snoozedRowsProp,
  snoozedOpen: snoozedOpenProp,
  onSnoozedOpenChange,
  urgentKeys,
  projectGroups,
  scopedKeys,
  activeScopeKeys = [],
  cardByKey,
  activeRootKey,
  sidebarThreadSortOrder,
  nowMs: nowMsProp,
  keyOf,
  sectionOf,
  renderRow,
  onNewThreadInProject,
  onOpenProjectSettings,
  onAddProject,
  onSetScopeKeys,
  onError,
  artifactFeed = null,
  activeThreadId = null,
  threadGroups = null,
  orchestration = null,
  onOpenBoard,
}: ThreadSidebarProjectsViewProps) {
  const groupingMode = grouping?.sidebarProjectGroupingMode ?? groupingModeProp ?? "repository";
  const webT = useWebT();
  const top = useTopSections();
  // + on a top section (#6109): the new-thread composer keeps the project the draft already targets (its picker stays
  // below the composer), and the thread it starts joins the section.
  const startNewThreadInSection = (section: { id: string; title: string }) => {
    setPendingTopSection(section);
    beginNewThreadDraft({ intent: "default" });
    if (!onNewThreadInProject) return currentPalettePort()?.openNewThread();
    const draft = newThreadDraftSession();
    onNewThreadInProject(draft.projectId, draft.logicalProjectKey);
  };
  const topList = <DeferredTopSectionList state={top} threads={shortcutThreads ?? roots} keyOf={keyOf}
    cardByKey={cardByKey} actions={shortcuts} active={activeThreadId} sortOrder={sidebarThreadSortOrder}
    onNewThread={startNewThreadInSection} />;
  const hiddenKeys = top.hideInProjects ? new Set(top.sections.flatMap(section => section.members)) : null;
  const previewCount = useClientSettings((s) => s.sidebarThreadPreviewCount);
  const [savedKeys, setCollapsedKeys] = useState(readCollapsedProjects);
  const collapsedKeys = savedKeys ?? new Set<string>();
  const localBudgets = useProjectBudgets();
  const limits = budgets ?? localBudgets;
  const [localSnoozedOpen, setLocalSnoozedOpen] = useState(false);

  const snoozedOpen = snoozedOpenProp ?? localSnoozedOpen;
  const toggleSnoozed = () => {
    const next = !snoozedOpen;
    if (onSnoozedOpenChange) onSnoozedOpenChange(next);
    else setLocalSnoozedOpen(next);
  };

  const toggleProject = (bucket: ProjectFolderBucket) => {
    const projectKey = bucket.key;
    // Owner rule 2026-12-05 (GOAT 1 keeps it, LegacySidebar.tsx:1382,1391 @916b5ccc1b2): collapsing a project puts it
    // back on its preview, so opening it again lists the short list. New threads arriving while it is open leave it alone.
    if (!bucketCollapsed(collapsedKeys, bucket)) limits.reset([bucket]);
    setCollapsedKeys((current) => {
      const next = new Set(current ?? []);
      if (bucketCollapsed(next, bucket)) expandBucket(next, bucket);
      else next.add(projectKey);
      return next;
    });
  };

  const handleAddProject = () => {
    if (onAddProject) onAddProject();
    else openCommandPalette({ open: "add-project" });
  };

  const projectGroupByKey = new Map(projectGroups.map((group) => [group.projectKey, group]));

  const startNewThreadInBucket = (bucket: ProjectFolderBucket) => {
    setPendingTopSection(null);
    const resolved = resolveGroupNewThreadTarget(
      bucket,
      projectGroupByKey.get(bucket.key),
      cardByKey,
      keyOf,
    );
    if (resolved?.kind === "local") {
      beginNewThreadDraft(resolved.remembered ? { intent: "explicit", machine: null } : { intent: "default" });
      targetNewThread(resolved.projectRef, bucket.key);
      if (onNewThreadInProject) {
        onNewThreadInProject(resolved.projectId, bucket.key);
      } else {
        currentPalettePort()?.openNewThread();
      }
      return;
    }
    if (resolved?.kind === "remote") {
      targetNewThreadRemoteGroup(resolved.machine, {
        logicalProjectKey: bucket.key,
        repositoryKey: resolved.repositoryKey,
        folder: resolved.folder,
        preferredProjectId: resolved.preferredProjectId,
        preferredWorkspaceRoot: resolved.preferredWorkspaceRoot,
      });
      if (onNewThreadInProject) {
        onNewThreadInProject(null, bucket.key);
      } else {
        currentPalettePort()?.openNewThread();
      }
      return;
    }
    beginNewThreadDraft({ intent: "default" });
    if (bucket.primaryProjectRef !== null) {
      targetNewThread(bucket.primaryProjectRef, bucket.key);
    }
    if (onNewThreadInProject) {
      onNewThreadInProject(bucket.primaryProjectId, bucket.key);
    } else {
      currentPalettePort()?.openNewThread();
    }
  };

  const openProjectOverflow = (bucket: ProjectFolderBucket, event: MouseEvent<HTMLButtonElement>) => {
    const isFiltered = activeScopeKeys.includes(bucket.key);
    const projectGroup = projectGroupByKey.get(bucket.key);
    const currentOverrides = grouping?.sidebarProjectGroupingOverrides ?? {};
    const physicalKeys = bucketPhysicalOverrideKeys(bucket, projectGroup);
    const supportsGrouping =
      physicalKeys.length > 0 &&
      (bucket.hasRepositoryIdentity === true || projectGroup?.repositoryIdentity != null);
    const hasExplicitOverride = physicalKeys.some((key) => currentOverrides[key] !== undefined);
    const isCurrentlySeparated =
      bucket.isSeparatedOverride === true ||
      (supportsGrouping &&
        physicalKeys.every((key) => (currentOverrides[key] ?? groupingMode) === "separate"));
    const items: ContextMenuItem<ProjectOverflowActionId>[] = [
      ...(bucket.key !== "folder:none"
        ? [{ id: "new-thread" as const, label: webT("sidebar.projects.menuNewThread") }]
        : []),
      ...(bucket.primaryProjectRef !== null
        ? [
            {
              id: "toggle-filter" as const,
              label: isFiltered
                ? webT("sidebar.projects.menuClearFilter")
                : webT("sidebar.projects.menuFilterByProject"),
            },
            { id: "project-settings" as const, label: webT("sidebar.projects.menuProjectSettings") },
          ]
        : []),
      ...(supportsGrouping
        ? [
            isCurrentlySeparated
              ? { id: "group-by-repo" as const, label: webT("sidebar.projects.menuGroupByRepo") }
              : { id: "keep-separate" as const, label: webT("sidebar.projects.menuKeepSeparate") },
            ...(hasExplicitOverride
              ? [{ id: "reset-grouping" as const, label: webT("sidebar.projects.menuResetGrouping") }]
              : []),
          ]
        : []),
      ...(bucket.workspaceRoot
        ? [{ id: "copy-path" as const, label: webT("sidebar.projects.menuCopyPath") }]
        : []),
    ];
    if (items.length === 0) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const position = {
      x: rect.right || event.clientX,
      y: rect.bottom || event.clientY,
    };
    const setScopeKeys = onSetScopeKeys ?? setThreadSidebarScopeKeys;
    void showContextMenuFallback(items, position).then((picked) => {
      if (picked === "new-thread") {
        startNewThreadInBucket(bucket);
      } else if (picked === "toggle-filter") {
        setScopeKeys(isFiltered ? [] : [bucket.key]);
      } else if (picked === "project-settings") {
        onOpenProjectSettings?.(bucket.primaryProjectId);
      } else if (picked === "keep-separate") {
        void updateClientSettings({
          sidebarProjectGroupingOverrides: buildGroupingOverridePatch(
            physicalKeys,
            groupingMode,
            currentOverrides,
            "separate",
          ),
        });
      } else if (picked === "group-by-repo") {
        void updateClientSettings({
          sidebarProjectGroupingOverrides: buildGroupingOverridePatch(
            physicalKeys,
            groupingMode,
            currentOverrides,
            "repository",
          ),
        });
      } else if (picked === "reset-grouping") {
        void updateClientSettings({
          sidebarProjectGroupingOverrides: buildGroupingOverridePatch(
            physicalKeys,
            groupingMode,
            currentOverrides,
            "reset",
          ),
        });
      } else if (picked === "copy-path" && bucket.workspaceRoot) {
        copySidebarText(bucket.workspaceRoot, "path", onError ?? (() => {}));
      }
    });
  };

  const nowMs = nowMsProp ?? Date.now();
  const snoozedKeySet = new Set<string>(snoozedRowsProp?.map(keyOf) ?? []);
  const isThreadSnoozed = (thread: EnvironmentThreadShell, key: string, card: Goat2SidebarCard | undefined) =>
    snoozedKeySet.has(key) ||
    (card !== undefined && cardSnoozed(card, nowMs)) ||
    sectionOf(thread) === "snoozed";

  // Partition ALL non-snoozed pinned root threads into Pinned (including priority / running / needs-you / unread
  // pinned threads that resolveThreadListSection ranks as "priority" in views with a Priority section).
  const providedPinnedKeys = new Set(pinnedRows.map(keyOf));
  const extraPinnedRoots = roots.filter((thread) => {
    const key = keyOf(thread);
    if (providedPinnedKeys.has(key)) return false;
    const card = cardByKey.get(key);
    if (thread.pinnedAt == null && card?.pinnedAt == null) return false;
    return !isThreadSnoozed(thread, key, card);
  });
  const effectivePinnedRows =
    extraPinnedRoots.length === 0
      ? pinnedRows
      : sortPinnedThreadsByOrderKey([...pinnedRows, ...extraPinnedRoots]);
  const pinnedKeySet = new Set(effectivePinnedRows.map(keyOf));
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
    const isSnoozed = isThreadSnoozed(thread, key, card);
    if (isSnoozed) {
      if (!snoozedKeySet.has(key)) {
        snoozedKeySet.add(key);
        derivedSnoozed.push(thread);
      }
      continue;
    }
    if (pinnedKeySet.has(key) || thread.pinnedAt != null || card?.pinnedAt != null) continue;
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
      displayName: webT("sidebar.projects.noProject"),
      groupedProjectCount: 1,
      primaryProjectRef: null,
      primaryProjectId: null,
      workspaceRoot: null,
      threads: noProjectThreads,
    });
  }

  // A hidden launcher can release a snoozed child after the original shelf was partitioned.
  const snoozedList = derivedSnoozed.length === 0
    ? snoozedRowsProp ?? []
    : [...(snoozedRowsProp ?? []), ...derivedSnoozed].sort((a, b) => wakeMsOf(a) - wakeMsOf(b));
  const visibleSnoozed = snoozedOpen
    ? snoozedList
    : snoozedList.filter((thread) => keyOf(thread) === activeRootKey);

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

  // A large workspace starts with at most three previews. Keep explicit choices,
  // including Expand all, through reordering, filtering and remounts.
  const largeList = orderedBuckets.length > 3;
  if (savedKeys === null && largeList && scopedKeys === null && (pages.length > 3 || roots.length > 30)) {
    setCollapsedKeys(new Set(orderedBuckets.slice(3).map(bucket => bucket.key)));
  }
  const rememberOpen = largeList || scopedKeys !== null;
  useEffect(() => {
    if (savedKeys !== null) writeCollapsedProjects(savedKeys, rememberOpen);
  }, [savedKeys, rememberOpen]);

  for (const bucket of orderedBuckets) {
    sortSettledSidebarThreads(bucket.threads, cardByKey, keyOf, sidebarThreadSortOrder);
  }

  if (effectivePinnedRows.length === 0 && orderedBuckets.length === 0 && snoozedList.length === 0) {
    return (
      <div
        data-goat2-thread-list=""
        data-sidebar-view="projects"
        className="flex flex-1 flex-col items-center gap-3 text-center"
      >
        <ul className="w-full text-left">{topList}</ul>
        <EmptyState role="status" className="my-auto px-3" icon={<FolderPlusIcon aria-hidden="true" />} title={webT("sidebar.projects.empty")}>
          <button
            type="button"
            data-projects-empty-add=""
            onClick={handleAddProject}
            className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-md border border-border bg-background px-3 text-xs font-medium text-sidebar-foreground transition-colors hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
          >
            <FolderPlusIcon aria-hidden="true" className="size-3.5 shrink-0" />
            <span>{webT("sidebar.projects.addProject")}</span>
          </button>
        </EmptyState>
      </div>
    );
  }

  const unreadRenderedKeys: string[] = [];
  const recordUnread = (thread: EnvironmentThreadShell) => {
    const key = keyOf(thread);
    if (cardByKey.get(key)?.unread === true) unreadRenderedKeys.push(key);
  };
  for (const thread of effectivePinnedRows) recordUnread(thread);
  for (const thread of visibleSnoozed) recordUnread(thread);
  const pagesByScope = new Map(pages.map((page) => [pageScope(page), page]));
  const bucketViews = orderedBuckets.map((bucket) => {
    const expanded = !bucketCollapsed(collapsedKeys, bucket);
    const extra = limits.extra(bucket);
    const budget = previewCount + extra;
    // Retain the full bucket for artifacts and cursors. Exclude each shortcut once, even in a host group.
    const excluded: EnvironmentThreadShell[] = [];
    const projectRows = hiddenKeys?.size ? bucket.threads.filter(thread => {
      const card = cardByKey.get(keyOf(thread));
      if (!card || !hiddenKeys.has(threadKey(card.id, card.machine))) return true;
      excluded.push(thread);
      return false;
    }) : bucket.threads;
    // P15-6 (#5498): an open project shows its thread group sections first; the threads they hold leave its own list.
    const grouped = expanded && orchestration !== null && threadGroups !== null && threadGroups.length > 0
      ? projectSections(threadGroups, projectRows, keyOf, (key) => cardByKey.get(key), bucket.localProjectIds ?? (bucket.primaryProjectId ? [bucket.primaryProjectId] : []))
      : null;
    const threads = grouped && grouped.sectioned.size > 0 ? projectRows.filter((thread) => !grouped.sectioned.has(keyOf(thread))) : projectRows;
    const sections = grouped?.sections ?? [];
    const urgentThreads = threads.filter((thread) => {
      const key = keyOf(thread);
      const section = sectionOf(thread);
      const card = cardByKey.get(key);
      return (section === "priority" && !card?.unread) || section === "active" || isUrgentProjectThread(key, card, urgentKeys);
    });
    const urgentKeySet = new Set(urgentThreads.map(keyOf));
    const ordinary = threads.filter((thread) => !urgentKeySet.has(keyOf(thread)));
    const visibleThreads = [...urgentThreads, ...(expanded ? ordinary.slice(0, budget) : [])];
    if (activeRootKey !== null && !visibleThreads.some((thread) => keyOf(thread) === activeRootKey)) {
      const selected = ordinary.find((thread) => keyOf(thread) === activeRootKey);
      if (selected) visibleThreads.push(selected);
    }
    for (const thread of visibleThreads) recordUnread(thread);
    for (const section of sections) for (const thread of section.threads) recordUnread(thread);

    // A registered local group can be empty. Remote and unregistered projects use the same
    // placement as their rows, including a checkout grouped under a local project.
    const members = new Set((bucket.localProjectIds ?? []).map((id) => GOAT2_ENVIRONMENT_ID + ":" + id));
    if (pages.length) for (const thread of bucket.threads) members.add(threadScope(thread));
    const memberPages = [...members].flatMap((key) => pagesByScope.get(key) ?? []);
    const { unseen, needed } = pageWindow(memberPages, ordinary, budget, sidebarThreadSortOrder,
      [...excluded, ...sections.flatMap((section) => section.threads)]);
    const hidden = threads.length - visibleThreads.length + unseen;
    return { bucket, expanded, extra, urgentThreads, visibleThreads, hidden, sections, unseen, needed };
  });
  const unreadStyleCss = unreadRenderedKeys
    .map((key) => ':where([data-goat2-thread-list]) [data-sidebar-row="' + CSS.escape(key) + '"] { --sidebar-unread-dot: block; }')
    .join("\n");

  // Collapse all / Expand all acts on the projects listed now (the project filter applies); projects outside it keep
  // their own state. One open project is enough to offer Collapse all. Collapsing puts each project back on its
  // preview, as a single collapse does; running and needs-you threads still show under a collapsed project.
  const visibleBucketKeys = orderedBuckets.map((bucket) => bucket.key);
  const allVisibleCollapsed = orderedBuckets.every((bucket) => bucketCollapsed(collapsedKeys, bucket));
  const toggleAllLabel = allVisibleCollapsed
    ? webT("sidebar.projects.expandAll")
    : webT("sidebar.projects.collapseAll");
  const toggleAllProjects = () => {
    if (allVisibleCollapsed) {
      setCollapsedKeys((current) => {
        const next = new Set(current ?? []);
        for (const bucket of orderedBuckets) expandBucket(next, bucket);
        return next;
      });
      return;
    }
    limits.reset(orderedBuckets);
    setCollapsedKeys((current) => {
      const next = new Set(current ?? []);
      for (const key of visibleBucketKeys) next.add(key);
      return next;
    });
  };

  return (
    <ul
      role="presentation"
      data-goat2-thread-list=""
      data-sidebar-view="projects"
      className="relative flex min-w-0 flex-1 flex-col gap-px px-1"
    >
      {unreadStyleCss ? <style data-goat2-unread-rows="">{unreadStyleCss}</style> : null}
      {effectivePinnedRows.length > 0 ? (
        <li key="pinned-header" data-sidebar-unparent-target="" data-testid="sidebar-pinned-header" className="mx-0.5 flex h-8 list-none items-center px-2">
          <span className="text-xs font-medium text-sidebar-muted-foreground">{webT("sidebar.projects.pinned")}</span>
        </li>
      ) : null}
      {effectivePinnedRows.map((thread) => renderRow(thread, "pinned"))}

      {topList}
      {orderedBuckets.length >= 2 ? (
        <li
          key="projects-header"
          data-sidebar-unparent-target=""
          data-testid="sidebar-projects-header"
          className="mx-0.5 flex h-8 list-none items-center gap-0.5 pr-1 pl-2"
        >
          <span className="min-w-0 flex-1 truncate text-xs font-medium text-sidebar-muted-foreground">
            {webT("sidebar.projects.header")}
          </span>
          <Tooltip>
            <TooltipTrigger
              render={
                <button
                  type="button"
                  data-projects-toggle-all={allVisibleCollapsed ? "expand" : "collapse"}
                  aria-label={toggleAllLabel}
                  onClick={toggleAllProjects}
                  className="flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-sm text-sidebar-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
                />
              }
            >
              {allVisibleCollapsed ? (
                <ChevronsUpDownIcon aria-hidden="true" className="size-3.5" />
              ) : (
                <ChevronsDownUpIcon aria-hidden="true" className="size-3.5" />
              )}
            </TooltipTrigger>
            <TooltipPopup side="top">{toggleAllLabel}</TooltipPopup>
          </Tooltip>
        </li>
      ) : null}

      {bucketViews.map(({ bucket, expanded, extra, urgentThreads, visibleThreads, hidden, sections, unseen, needed }) => {

        return (
          <li
            key={bucket.key}
            data-project-group={bucket.key}
            className="list-none"
          >
            <div className="group/project-row mx-0.5 flex h-8 items-center gap-0.5 rounded-md pr-1 hover:bg-sidebar-accent">
              <button
                type="button"
                aria-expanded={expanded}
                data-sidebar-unparent-target=""
                data-project-group-toggle={bucket.key}
                onClick={() => toggleProject(bucket)}
                className="flex h-8 min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-sm font-medium text-sidebar-foreground/90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
              >
                <ChevronRightIcon
                  aria-hidden="true"
                  className={`-ml-0.5 size-3.5 shrink-0 text-muted-foreground/70 transition-transform duration-150 ${
                    expanded ? "rotate-90" : ""
                  }`}
                />
                {bucket.project ? (
                  <ProjectFavicon project={bucket.project} className="size-4 shrink-0" />
                ) : (
                  <FolderIcon aria-hidden="true" data-project-icon="folder" className="size-4 shrink-0 text-muted-foreground" />
                )}
                <span className="min-w-0 flex-1 truncate">{bucket.displayName}</span>
                {bucket.pathHint ? (
                  <span data-project-path={bucket.key} className="min-w-0 shrink-[100] truncate text-3xs text-secondary-label">
                    {bucket.pathHint}
                  </span>
                ) : null}
                {bucket.machineName ? (
                  <span data-project-machine={bucket.key} className="min-w-0 shrink-[100] truncate text-3xs text-secondary-label">
                    {bucket.machineName}
                  </span>
                ) : null}
                {bucket.groupedProjectCount > 1 ? (
                  <span className="min-w-0 shrink-[100] truncate text-3xs text-secondary-label">
                    {webT("sidebar.projects.groupedCount", { count: bucket.groupedProjectCount })}
                  </span>
                ) : null}
                {bucket.isSeparatedOverride ? (
                  <span
                    data-project-grouping-override="separate"
                    className="min-w-0 shrink-[100] truncate text-3xs text-secondary-label"
                  >
                    {webT("sidebar.projects.separatedTag")}
                  </span>
                ) : null}
                {bucket.threads.length + unseen > 0 ? (
                  <span className="shrink-0 text-xs font-normal tabular-nums text-sidebar-muted-foreground">
                    {bucket.threads.length + unseen}
                  </span>
                ) : null}
                {!expanded && urgentThreads.length > 0 ? (() => {
                  const needsYouCount = urgentThreads.filter((item) => {
                    const card = cardByKey.get(keyOf(item));
                    return card?.status === "needs_you" || card?.needsYou != null;
                  }).length;
                  const dotLabel =
                    needsYouCount > 0
                      ? webT("sidebar.projects.attentionCount", { count: needsYouCount })
                      : webT("sidebar.projects.activeCount", { count: urgentThreads.length });
                  return (
                    <>
                      <span
                        data-project-attention-dot={bucket.key}
                        data-project-attention-kind={needsYouCount > 0 ? "needs-you" : "active"}
                        aria-hidden="true"
                        className="size-1.5 shrink-0 rounded-full"
                        style={{
                          backgroundColor:
                            needsYouCount > 0
                              ? "var(--signal-needs)"
                              : "var(--goat2-muted, #8C8C8C)",
                        }}
                      />
                      <span className="sr-only">{dotLabel}</span>
                    </>
                  );
                })() : null}
              </button>

              {bucket.primaryProjectRef !== null || (bucket.key !== "folder:none" && (bucket.hasRepositoryIdentity || bucket.threads.some((t) => cardByKey.get(keyOf(t))?.machine != null))) ? (
                <div className="flex shrink-0 items-center gap-0.5">
                  <button
                    type="button"
                    data-project-new-thread={bucket.key}
                    aria-label={webT("sidebar.projects.newThreadIn", { name: bucket.displayName })}
                    onClick={() => startNewThreadInBucket(bucket)}
                    className="flex size-6 cursor-pointer items-center justify-center rounded-sm text-sidebar-muted-foreground transition-colors hover:bg-background/80 hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
                  >
                    <PlusIcon aria-hidden="true" className="size-3.5" />
                  </button>
                  <button
                    type="button"
                    data-project-overflow={bucket.key}
                    aria-label={webT("sidebar.projects.moreActionsFor", { name: bucket.displayName })}
                    onClick={(event) => openProjectOverflow(bucket, event)}
                    className="flex size-6 cursor-pointer items-center justify-center rounded-sm text-sidebar-muted-foreground transition-colors hover:bg-background/80 hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
                  >
                    <EllipsisIcon aria-hidden="true" className="size-3.5" />
                  </button>
                </div>
              ) : null}
            </div>

            {sections.length > 0 && orchestration !== null ? (
              <DeferredThreadGroupSections
                sections={sections.map(({ group, threads }) => {
                  // A folded section keeps its running, needs-you and open threads in sight, as a folded project does.
                  const kept = threads.filter((thread) => {
                    const key = keyOf(thread);
                    return key === activeRootKey || isUrgentProjectThread(key, cardByKey.get(key), urgentKeys);
                  });
                  const openPrCount = threads.reduce(
                    (total, thread) =>
                      total +
                      (cardByKey.get(keyOf(thread))?.pullRequests?.filter((pr) => pr.state === "open").length ?? 0),
                    0,
                  );
                  return {
                    group,
                    rows: threads.map((thread) => renderRow(thread, sectionOf(thread))),
                    urgentRows: kept.map((thread) => renderRow(thread, sectionOf(thread))),
                    openPrCount,
                  };
                })}
                groups={threadGroups ?? []}
                port={orchestration}
                onOpenBoard={(groupId) => onOpenBoard?.(groupId)}
                onError={(message) => onError?.(message)}
              />
            ) : null}
            {visibleThreads.length > 0 || (expanded && (hidden > 0 || needed.length > 0 || extra > 0)) ? (
              <ul role="presentation" className="flex flex-col gap-px pl-2">
                {visibleThreads.map((thread) => renderRow(thread, sectionOf(thread)))}
                {expanded ? (
                  <>
                    <FillWindow pager={pager} needed={needed} sort={sidebarThreadSortOrder} />
                    <PageControls
                      pager={pager} needed={needed} sort={sidebarThreadSortOrder}
                      project={bucket.key} hidden={hidden} expanded={extra > 0}
                      more={() => limits.more(bucket)} less={() => limits.reset([bucket])}
                    />
                  </>
                ) : null}
              </ul>
            ) : expanded && sections.length === 0 ? (
              <p className="px-7 py-1 text-xs text-sidebar-muted-foreground">
                {webT("sidebar.projects.noThreads")}
              </p>
            ) : null}
            {expanded && artifactFeed !== null ? (
              <ul role="presentation" className="flex flex-col gap-px pl-2">
                <SidebarProjectArtifacts
                  groupKey={bucket.key}
                  entries={bucketArtifacts(artifactFeed, bucket, cardByKey, keyOf)}
                  activeThreadId={activeThreadId}
                />
              </ul>
            ) : null}
          </li>
        );
      })}

      {snoozedList.length > 0 ? (
        <li key="projects-snoozed-group" data-projects-snoozed="" className="mt-2 list-none">
          <button
            type="button"
            data-sidebar-unparent-target=""
            data-projects-snoozed-toggle=""
            aria-expanded={snoozedOpen}
            onClick={toggleSnoozed}
            className="mx-0.5 flex h-8 w-[calc(100%-0.25rem)] cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-xs font-medium text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
          >
            <ChevronRightIcon
              aria-hidden="true"
              className={`-ml-0.5 size-3.5 shrink-0 text-muted-foreground/70 transition-transform duration-150 ${
                snoozedOpen ? "rotate-90" : ""
              }`}
            />
            <MoonIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground/70" />
            <span className="min-w-0 flex-1 truncate">
              {webT("sidebar.projects.snoozedRow", { count: snoozedList.length })}
            </span>
          </button>
          {visibleSnoozed.length > 0 ? (
            <ul role="presentation" className="flex flex-col gap-px pl-2">
              {visibleSnoozed.map((thread) => renderRow(thread, "snoozed"))}
            </ul>
          ) : null}
        </li>
      ) : null}

      <li key="projects-footer-add" className="mt-auto list-none pt-2">
        <button
          type="button"
          data-projects-footer-add=""
          onClick={handleAddProject}
          className="mx-0.5 flex h-8 w-[calc(100%-0.25rem)] cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-xs font-medium text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
        >
          <FolderPlusIcon aria-hidden="true" className="size-3.5 shrink-0" />
          <span className="truncate">{webT("sidebar.projects.addProject")}</span>
        </button>
      </li>
    </ul>
  );
}
