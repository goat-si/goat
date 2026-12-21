// Projects view for ThreadSidebarList.
// Renders Pinned threads, collapsible project/repository folder groups (always surfacing running &
// needs-you threads even when collapsed or beyond previewCount), a single folded "Snoozed · N" row,
// per-project "+" new-thread and overflow actions, a "Projects" row whose one button collapses or expands every
// visible project at once (shown from two projects up), and an "Add project" CTA.
import { useEffect, useState, type MouseEvent, type ReactNode } from "react";
import type { ContextMenuItem, ScopedProjectRef } from "@goat2/contracts";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { sortPinnedThreadsByOrderKey } from "@goat2/client/thread-sort";
import { FillWindow, PageControls, pageScope, pageWindow, threadScope, useProjectBudgets } from "./sidebarPaging.tsx";
import type { ProjectCardPager, ProjectPageState } from "@goat2/client";
import type { SidebarThreadSortOrder } from "@goat2/contracts/settings";
import { cardSnoozed } from "../host/cardSnooze.ts";
import { useWebT } from "../i18n/index.ts";
import { openCommandPalette } from "../commandPaletteBus.ts";
import { ProjectFavicon, type ProjectFaviconProject } from "../components/ProjectFavicon.tsx";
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
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip.tsx";
import type { SidebarSection } from "../components/Sidebar.logic.ts";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import type { SidebarProjectSnapshot } from "../sidebarProjectGrouping.ts";
import { useClientSettings } from "../hooks/useSettings.ts";
import { newThreadDraftSession, targetNewThread } from "../newThreadDraft.ts";
import { currentPalettePort } from "../palette/palettePort.ts";
import { folderPlacementOf, projectHoldingCard } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { localRepositoryCardGroupOf, remoteCardGroupOf, sortSettledSidebarThreads } from "./sidebarProjects.ts";
import { setThreadSidebarScopeKeys } from "./ThreadSidebarHeader.tsx";
import { copySidebarText } from "./threadMenu.ts";
import { SidebarProjectArtifacts, type SidebarArtifactEntry } from "./SidebarProjectArtifacts.tsx";
import { artifactsScopeKey, type ArtifactsFeed } from "../host/artifacts.ts";
import type { ThreadGroup } from "@goat2/contracts-rs";
import { projectSections } from "../features/orchestration/index.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { useTopSections } from "./topSections.ts";
import { setPendingTopSection } from "./newThreadSection.ts";
import type { ShortcutActions } from "./TopSectionList.tsx";
import { DeferredTopSectionList, DeferredThreadGroupSections } from "../orchestration/lazy.ts";
import type { SectionCommandPort } from "../orchestration/sectionMenu.ts";

/** A group's artifacts: this machine's of its member projects, and any machine's made by a thread it shows. */
function bucketArtifacts(
  feed: ArtifactsFeed,
  bucket: ProjectFolderBucket,
  cardByKey: ReadonlyMap<string, Goat2SidebarCard>,
  keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string,
): SidebarArtifactEntry[] {
  const entries: SidebarArtifactEntry[] = [];
  const projectIds = new Set(bucket.localProjectIds ?? []);
  // The threads this group shows, by machine ("" for this machine): an artifact a listed thread made belongs here too.
  const threadsByMachine = new Map<string, { readonly machine: { readonly nodeId: string; readonly name: string } | null; readonly ids: Set<string> }>();
  for (const thread of bucket.threads) {
    const card = cardByKey.get(keyOf(thread));
    if (!card) continue;
    const nodeId = card.machine?.nodeId ?? "";
    const entry = threadsByMachine.get(nodeId) ?? { machine: card.machine ?? null, ids: new Set<string>() };
    entry.ids.add(card.id);
    threadsByMachine.set(nodeId, entry);
    // A local thread's project names the group's project even when it is not a registered project here.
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

/** A project is collapsed under its key or, for a folder bucket, under a key one of its folders had before. */
function bucketCollapsed(collapsed: ReadonlySet<string>, bucket: Pick<ProjectFolderBucket, "key" | "aliasKeys">): boolean {
  return collapsed.has(bucket.key) || (bucket.aliasKeys ?? []).some((alias) => collapsed.has(alias));
}

/** Opens a project: drops its key and every earlier key it was collapsed under. */
function expandBucket(collapsed: Set<string>, bucket: Pick<ProjectFolderBucket, "key" | "aliasKeys">): void {
  collapsed.delete(bucket.key);
  for (const alias of bucket.aliasKeys ?? []) collapsed.delete(alias);
}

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

type ProjectOverflowActionId = "new-thread" | "toggle-filter" | "project-settings" | "copy-path";

interface ProjectFolderBucket {
  readonly key: string;
  readonly displayName: string;
  /** The machine a folder bucket of another machine's threads is on (GOAT 1 ProjectEnvironmentBadge "On <machine>"). */
  readonly machineName?: string | undefined;
  /** A folder bucket's parent folders, shown when another folder bucket of the same machine has the same name. */
  readonly pathHint?: string | undefined;
  /** Earlier keys of a folder bucket (one per folder, from before buckets merged by repository). */
  readonly aliasKeys?: readonly string[] | undefined;
  readonly groupedProjectCount: number;
  readonly primaryProjectRef: ScopedProjectRef | null;
  readonly primaryProjectId: string | null;
  readonly workspaceRoot: string | null;
  /** The project a project bucket draws its logo from (ProjectFavicon); folder buckets have none and draw a folder. */
  readonly project?: ProjectFaviconProject | undefined;
  readonly threads: EnvironmentThreadShell[];
  /** This machine's member project ids (GOAT Artifacts P1-D: the group's artifacts). */
  readonly localProjectIds?: readonly string[];
}

/** A project-less card's place among the folder buckets: its machine ("" here), repository key and folder. */
interface FolderMember {
  readonly thread: EnvironmentThreadShell;
  readonly scope: string;
  readonly machineName: string | undefined;
  readonly repositoryKey: string | null;
  readonly root: string;
  readonly title: string;
  readonly exact: boolean;
}

/**
 * Folder buckets of project-less cards, one per repository per machine (audit P1-5): cards of one machine join when
 * they name the same repository key (ThreadCard.repositoryKey, GOAT 1's repository grouping key, projectGrouping.ts
 * :120-167 @916b5ccc1b2) or the same folder, so a checkout the host reported and a worktree card from before it did
 * list once. A bucket's key is its machine and its repository key (the least one), else its folder; its name is the
 * main checkout its host reported, else its shortest folder. Same-named buckets of one machine show their parent
 * folders, as few as tell them apart.
 */
function folderBucketsOf(members: readonly FolderMember[]): ProjectFolderBucket[] {
  interface Node { up: Node | null; readonly member: FolderMember }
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
  const nodes: Node[] = members.map((member) => ({ up: null, member }));
  const firstBy = new Map<string, Node>();
  for (const node of nodes) {
    const { scope, root, repositoryKey } = node.member;
    const links = [`root\0${scope}\0${root}`];
    if (repositoryKey !== null) links.push(`repo\0${scope}\0${repositoryKey}`);
    for (const link of links) {
      const first = firstBy.get(link);
      if (first === undefined) {
        firstBy.set(link, node);
        continue;
      }
      const a = top(node);
      const b = top(first);
      if (a !== b) a.up = b;
    }
  }
  const groups = new Map<Node, FolderMember[]>();
  for (const node of nodes) {
    const root = top(node);
    groups.set(root, [...(groups.get(root) ?? []), node.member]);
  }
  const scopePrefix = (scope: string) => (scope === "" ? "" : `@${scope}:`);
  const buckets = [...groups.values()].flatMap((group) => {
    const [named] = group.toSorted((a, b) => Number(b.exact) - Number(a.exact) || a.root.length - b.root.length || a.root.localeCompare(b.root));
    if (named === undefined) return [];
    const [repositoryKey] = group.flatMap((member) => (member.repositoryKey === null ? [] : [member.repositoryKey])).toSorted();
    const scope = scopePrefix(named.scope);
    const key = repositoryKey === undefined ? `folder:${scope}${named.root}` : `folder:${scope}repo:${repositoryKey}`;
    // The keys these folders had before buckets merged by repository: a project collapsed under one stays collapsed.
    const aliasKeys = [...new Set(group.map((member) => `folder:${scopePrefix(member.scope)}${member.root}`))].filter((alias) => alias !== key);
    return [{
      key,
      aliasKeys,
      scope: named.scope,
      root: named.root,
      displayName: named.title,
      machineName: named.machineName,
      groupedProjectCount: 1,
      primaryProjectRef: null,
      primaryProjectId: null,
      workspaceRoot: null,
      threads: group.map((member) => member.thread),
    }];
  });
  const sameName = new Map<string, typeof buckets>();
  for (const bucket of buckets) {
    const name = `${bucket.scope}\0${bucket.displayName}`;
    sameName.set(name, [...(sameName.get(name) ?? []), bucket]);
  }
  const hints = new Map<string, string>();
  for (const clash of sameName.values()) {
    if (clash.length < 2) continue;
    const parentsOf = clash.map((bucket) => ({ key: bucket.key, parents: bucket.root.split(/[\\/]/).filter(Boolean).slice(0, -1) }));
    const longest = Math.max(...parentsOf.map(({ parents }) => parents.length));
    let depth = 1;
    while (depth < longest && new Set(parentsOf.map(({ parents }) => parents.slice(-depth).join("/"))).size < clash.length) depth += 1;
    for (const { key, parents } of parentsOf) hints.set(key, parents.slice(-depth).join("/") || "/");
  }
  return buckets.map(({ scope: _scope, root: _root, ...bucket }) => ({ ...bucket, pathHint: hints.get(bucket.key) }));
}

export interface ThreadSidebarProjectsViewProps {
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
  const webT = useWebT();
  const top = useTopSections();
  // + on a top section (#6109): the new-thread composer keeps the project the draft already targets (its picker stays
  // below the composer), and the thread it starts joins the section.
  const startNewThreadInSection = (section: { id: string; title: string }) => {
    setPendingTopSection(section);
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

  const startNewThreadInBucket = (bucket: ProjectFolderBucket) => {
    setPendingTopSection(null);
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
    const items: ContextMenuItem<ProjectOverflowActionId>[] = [
      { id: "new-thread", label: webT("sidebar.projects.menuNewThread") },
      {
        id: "toggle-filter",
        label: isFiltered
          ? webT("sidebar.projects.menuClearFilter")
          : webT("sidebar.projects.menuFilterByProject"),
      },
      { id: "project-settings", label: webT("sidebar.projects.menuProjectSettings") },
      ...(bucket.workspaceRoot
        ? [{ id: "copy-path" as const, label: webT("sidebar.projects.menuCopyPath") }]
        : []),
    ];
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
  const bucketsByKey = new Map<string, ProjectFolderBucket>();

  for (const group of projectGroups) {
    const inScope =
      scopedKeys === null ||
      group.memberProjectRefs.some((ref) => scopedKeys.has(`${ref.environmentId}:${ref.projectId}`));
    if (!inScope) continue;
    const primaryRef = group.memberProjectRefs[0] ?? null;
    const primaryProjectId = primaryRef ? String(primaryRef.projectId) : String(group.id);
    const workspaceRoot = group.workspaceRoot?.trim() ? group.workspaceRoot : null;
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
    });
    for (const ref of group.memberProjectRefs) {
      groupKeyByMemberRef.set(`${ref.environmentId}:${ref.projectId}`, group.projectKey);
    }
  }

  const noProjectThreads: EnvironmentThreadShell[] = [];
  const folderMembers: FolderMember[] = [];
  // This machine's project roots, by group: a project-less card here shows under the project holding its checkout,
  // as the host's Projects::containing files a new thread and the phone shell places it (folderPlacement.ts).
  const localGroupRoots = [...bucketsByKey.keys()].flatMap((groupKey) => {
    const group = projectGroups.find((candidate) => candidate.projectKey === groupKey);
    if (!group) return [];
    return [group, ...group.memberProjects]
      .filter((project) => project.environmentId === GOAT2_ENVIRONMENT_ID && project.workspaceRoot.trim().length > 0)
      .map((project) => ({ id: groupKey, workspaceRoot: project.workspaceRoot }));
  });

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
    // A thread on another machine shows under the project here it works in (remoteCardGroupOf), as GOAT 1 shows a
    // machine's thread under the project group its repository joins.
    const matchedGroupKey = card?.machine
      ? remoteCardGroupOf(card, projectGroups)?.projectKey
      : card?.projectId != null
        ? groupKeyByMemberRef.get(`${thread.environmentId}:${card.projectId}`)
        : card
          ? (projectHoldingCard(card, localGroupRoots)?.id ?? localRepositoryCardGroupOf(card, projectGroups)?.projectKey)
          : undefined;
    const matchedBucket = matchedGroupKey === undefined ? undefined : bucketsByKey.get(matchedGroupKey);
    if (matchedBucket !== undefined) {
      matchedBucket.threads.push(thread);
      continue;
    }
    // A thread without a project here: under the checkout it works in, per machine (a linked worktree counts as its
    // main checkout) and repository (folderBucketsOf), or in "No project" outside every repository
    // (@goat2/contracts-rs folderPlacement.ts).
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
      root: placement.root,
      title: placement.title,
      exact: placement.exact,
    });
  }
  const fallbackBuckets: ProjectFolderBucket[] = folderBucketsOf(folderMembers);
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
        <p role="status" className="mt-auto px-3 text-xs text-sidebar-muted-foreground">
          {webT("sidebar.projects.empty")}
        </p>
        <button
          type="button"
          data-projects-empty-add=""
          onClick={handleAddProject}
          className="mb-auto inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-md border border-border bg-background px-3 text-xs font-medium text-sidebar-foreground transition-colors hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
        >
          <FolderPlusIcon aria-hidden="true" className="size-3.5 shrink-0" />
          <span>{webT("sidebar.projects.addProject")}</span>
        </button>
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
    .map((key) => ':where([data-goat2-thread-list]) [data-sidebar-row="' + CSS.escape(key) + '"] span[dir] { font-weight: 600; }')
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
      className="relative flex flex-1 flex-col gap-px"
    >
      {unreadStyleCss ? <style data-goat2-unread-rows="">{unreadStyleCss}</style> : null}
      {effectivePinnedRows.length > 0 ? (
        <li key="pinned-header" data-sidebar-unparent-target="" data-testid="sidebar-pinned-header" className="mx-0.5 flex h-8 list-none items-center px-2">
          <span className="text-xs font-medium text-sidebar-foreground">{webT("sidebar.projects.pinned")}</span>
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
          <span className="min-w-0 flex-1 truncate text-xs font-medium text-sidebar-foreground">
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
                              ? "var(--goat2-accent-blue, #0169CC)"
                              : "var(--goat2-muted, #8C8C8C)",
                        }}
                      />
                      <span className="sr-only">{dotLabel}</span>
                    </>
                  );
                })() : null}
              </button>

              {bucket.primaryProjectRef !== null ? (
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
