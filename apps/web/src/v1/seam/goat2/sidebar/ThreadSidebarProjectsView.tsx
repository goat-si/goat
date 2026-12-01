// GOAT 2 Projects view for ThreadSidebarList (1:1 parity with GOAT 1 LegacySidebar projects grouping).
// Renders Pinned threads (if any) followed by collapsible project/repository folder groups containing
// their threads, respecting sidebarProjectGroupingMode, sidebarProjectSortOrder, sidebarThreadSortOrder,
// and sidebarThreadPreviewCount.
import { useState, type ReactNode } from "react";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import type { SidebarThreadSortOrder } from "@goat/contracts/settings";
import { ProjectMonogram } from "../../../components/ProjectMonogram.tsx";
import { ChevronRightIcon } from "../../../components/solar/index.tsx";
import type { SidebarSection } from "../../../components/Sidebar.logic.ts";
import { deriveProjectIdentity } from "../../../projectIdentity.ts";
import type { SidebarProjectSnapshot } from "../../../sidebarProjectGrouping.ts";
import { useClientSettings } from "../../hooks/useSettings.ts";
import { projectFolderOf, type Goat2SidebarCard } from "./cardShell.ts";
import { sortSettledSidebarThreads } from "./sidebarProjects.ts";

const COLLAPSED_PROJECTS_STORAGE_KEY = "goat2:sidebar:collapsed-projects";

function readCollapsedProjects(): ReadonlySet<string> {
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") return new Set();
    const raw = window.localStorage.getItem(COLLAPSED_PROJECTS_STORAGE_KEY);
    if (!raw) return new Set();
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter((item): item is string => typeof item === "string"));
  } catch {
    return new Set();
  }
}

function writeCollapsedProjects(collapsed: ReadonlySet<string>): void {
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") return;
    if (collapsed.size === 0) {
      window.localStorage.removeItem(COLLAPSED_PROJECTS_STORAGE_KEY);
    } else {
      window.localStorage.setItem(COLLAPSED_PROJECTS_STORAGE_KEY, JSON.stringify([...collapsed]));
    }
  } catch {
    // Ignore storage failures in private browsing or restricted contexts.
  }
}

interface ProjectFolderBucket {
  readonly key: string;
  readonly displayName: string;
  readonly groupedProjectCount: number;
  readonly threads: EnvironmentThreadShell[];
}

export interface ThreadSidebarProjectsViewProps {
  readonly roots: ReadonlyArray<EnvironmentThreadShell>;
  readonly pinnedRows: ReadonlyArray<EnvironmentThreadShell>;
  readonly projectGroups: ReadonlyArray<SidebarProjectSnapshot>;
  readonly scopedKeys: ReadonlySet<string> | null;
  readonly cardByKey: ReadonlyMap<string, Goat2SidebarCard>;
  readonly activeRootKey: string | null;
  readonly sidebarThreadSortOrder: SidebarThreadSortOrder;
  readonly keyOf: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => string;
  readonly sectionOf: (thread: EnvironmentThreadShell) => SidebarSection;
  readonly renderRow: (thread: EnvironmentThreadShell, section: SidebarSection, parentKey?: string) => ReactNode;
}

export function ThreadSidebarProjectsView({
  roots,
  pinnedRows,
  projectGroups,
  scopedKeys,
  cardByKey,
  activeRootKey,
  sidebarThreadSortOrder,
  keyOf,
  sectionOf,
  renderRow,
}: ThreadSidebarProjectsViewProps) {
  const previewCount = useClientSettings((s) => s.sidebarThreadPreviewCount);
  const [collapsedKeys, setCollapsedKeys] = useState<ReadonlySet<string>>(() => readCollapsedProjects());
  const [expandedAllKeys, setExpandedAllKeys] = useState<ReadonlySet<string>>(() => new Set());

  const toggleProject = (projectKey: string) => {
    setCollapsedKeys((current) => {
      const next = new Set(current);
      if (next.has(projectKey)) next.delete(projectKey);
      else next.add(projectKey);
      writeCollapsedProjects(next);
      return next;
    });
  };

  const toggleShowAll = (projectKey: string) => {
    setExpandedAllKeys((current) => {
      const next = new Set(current);
      if (next.has(projectKey)) next.delete(projectKey);
      else next.add(projectKey);
      return next;
    });
  };

  const pinnedKeySet = new Set(pinnedRows.map(keyOf));
  const groupKeyByMemberRef = new Map<string, string>();
  const bucketsByKey = new Map<string, ProjectFolderBucket>();

  for (const group of projectGroups) {
    const inScope =
      scopedKeys === null ||
      group.memberProjectRefs.some((ref) => scopedKeys.has(`${ref.environmentId}:${ref.projectId}`));
    if (!inScope) continue;
    bucketsByKey.set(group.projectKey, {
      key: group.projectKey,
      displayName: group.displayName,
      groupedProjectCount: group.groupedProjectCount,
      threads: [],
    });
    for (const ref of group.memberProjectRefs) {
      groupKeyByMemberRef.set(`${ref.environmentId}:${ref.projectId}`, group.projectKey);
    }
  }

  const fallbackBuckets = new Map<string, ProjectFolderBucket>();

  for (const thread of roots) {
    const key = keyOf(thread);
    if (pinnedKeySet.has(key)) continue;
    const card = cardByKey.get(key);
    const matchedGroupKey =
      card?.projectId != null ? groupKeyByMemberRef.get(`${thread.environmentId}:${card.projectId}`) : undefined;
    if (matchedGroupKey !== undefined) {
      bucketsByKey.get(matchedGroupKey)?.threads.push(thread);
      continue;
    }
    const folder = card ? projectFolderOf(card) : "";
    const fallbackKey = folder ? `folder:${folder}` : "folder:ungrouped";
    const existing = fallbackBuckets.get(fallbackKey);
    if (existing) {
      existing.threads.push(thread);
    } else {
      fallbackBuckets.set(fallbackKey, {
        key: fallbackKey,
        displayName: folder || "Other threads",
        groupedProjectCount: 1,
        threads: [thread],
      });
    }
  }

  const orderedBuckets: ProjectFolderBucket[] = [
    ...bucketsByKey.values(),
    ...[...fallbackBuckets.values()].sort((a, b) => a.displayName.localeCompare(b.displayName)),
  ];

  for (const bucket of orderedBuckets) {
    sortSettledSidebarThreads(bucket.threads, cardByKey, keyOf, sidebarThreadSortOrder);
  }

  if (pinnedRows.length === 0 && orderedBuckets.length === 0) {
    return (
      <p
        role="status"
        data-sidebar-view="projects"
        className="px-2 py-6 text-center text-xs text-sidebar-muted-foreground"
      >
        No projects or threads yet
      </p>
    );
  }

  return (
    <ul
      role="presentation"
      data-goat2-thread-list=""
      data-sidebar-view="projects"
      className="relative flex flex-1 flex-col gap-px"
    >
      {pinnedRows.length > 0 ? (
        <li key="pinned-header" data-testid="sidebar-pinned-header" className="mx-0.5 flex h-8 list-none items-center px-2">
          <span className="text-xs font-medium text-sidebar-foreground">Pinned</span>
        </li>
      ) : null}
      {pinnedRows.map((thread) => renderRow(thread, "pinned"))}

      {orderedBuckets.map((bucket) => {
        const expanded = !collapsedKeys.has(bucket.key);
        const showAll = expandedAllKeys.has(bucket.key);
        const identity = deriveProjectIdentity(bucket.displayName);

        let visibleThreads: EnvironmentThreadShell[] = [];
        if (expanded) {
          if (showAll || bucket.threads.length <= previewCount) {
            visibleThreads = bucket.threads;
          } else {
            visibleThreads = bucket.threads.slice(0, previewCount);
            if (activeRootKey !== null && !visibleThreads.some((t) => keyOf(t) === activeRootKey)) {
              const activeThread = bucket.threads.find((t) => keyOf(t) === activeRootKey);
              if (activeThread) visibleThreads = [...visibleThreads, activeThread];
            }
          }
        }
        const hiddenCount = expanded ? Math.max(0, bucket.threads.length - visibleThreads.length) : 0;

        return (
          <li
            key={bucket.key}
            data-project-group={bucket.key}
            className="list-none"
          >
            <button
              type="button"
              aria-expanded={expanded}
              data-project-group-toggle={bucket.key}
              onClick={() => toggleProject(bucket.key)}
              className="mx-0.5 flex h-8 w-[calc(100%-0.25rem)] cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-sm font-medium text-sidebar-foreground/90 hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
            >
              <ChevronRightIcon
                aria-hidden
                className={`-ml-0.5 size-3.5 shrink-0 text-muted-foreground/70 transition-transform duration-150 ${
                  expanded ? "rotate-90" : ""
                }`}
              />
              <ProjectMonogram text={identity.monogram} color={identity.color} className="size-4 shrink-0" />
              <span className="min-w-0 flex-1 truncate">{bucket.displayName}</span>
              {bucket.groupedProjectCount > 1 ? (
                <span className="min-w-0 shrink-[100] truncate text-3xs text-secondary-label">
                  {bucket.groupedProjectCount} projects
                </span>
              ) : null}
              {bucket.threads.length > 0 ? (
                <span className="shrink-0 text-xs font-normal tabular-nums text-sidebar-muted-foreground">
                  {bucket.threads.length}
                </span>
              ) : null}
            </button>

            {expanded ? (
              bucket.threads.length > 0 ? (
                <ul role="presentation" className="flex flex-col gap-px pl-2">
                  {visibleThreads.map((thread) => renderRow(thread, sectionOf(thread)))}
                  {hiddenCount > 0 ? (
                    <li className="mx-0.5 list-none">
                      <button
                        type="button"
                        data-project-show-more={bucket.key}
                        onClick={() => toggleShowAll(bucket.key)}
                        className="flex h-7 w-full cursor-pointer items-center rounded-md px-2 text-left text-xs text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
                      >
                        Show {hiddenCount} more
                      </button>
                    </li>
                  ) : showAll && bucket.threads.length > previewCount ? (
                    <li className="mx-0.5 list-none">
                      <button
                        type="button"
                        data-project-show-less={bucket.key}
                        onClick={() => toggleShowAll(bucket.key)}
                        className="flex h-7 w-full cursor-pointer items-center rounded-md px-2 text-left text-xs text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
                      >
                        Show less
                      </button>
                    </li>
                  ) : null}
                </ul>
              ) : (
                <p className="px-7 py-1 text-xs text-sidebar-muted-foreground">No threads</p>
              )
            ) : null}
          </li>
        );
      })}
    </ul>
  );
}
