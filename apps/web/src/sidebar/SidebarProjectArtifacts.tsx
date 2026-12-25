// GOAT Artifacts P1-D: a project's collapsible "Artifacts (N)" row in the thread sidebar's Projects view. It lists this
// artifacts of the group's projects on this machine and on the machines its threads run on, last changed first. A row opens the artifact in the active thread's right panel, or in the Artifacts page's own right panel
// when no thread is open (ART-UX). Collapsed by default, remembered per project group like the groups themselves.
import { useState } from "react";
import type { ArtifactFacetCount, ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { ARTIFACT_LIBRARY_PROJECT_FACETS, artifactsScopeKey, isArtifactLibraryOutdated as isOutdated, librarySource, servesArtifactLibrary, type ArtifactLibraryFilter } from "../host/artifacts.ts";
import { useArtifactFacets, useArtifactScopes, useArtifactsFeed, useArtifactWindows } from "../artifacts/useArtifacts.ts";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { useWebT } from "../i18n/index.ts";
import { ArtifactKindIcon, ArtifactsIcon, ArtifactStarIcon } from "../artifacts/ArtifactIcons.tsx";
import { ArtifactQuickActions } from "../artifacts/ArtifactQuickActions.tsx";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { openArtifactsStudio, openInArtifacts } from "../artifacts/navigation.ts";
import { ChevronRightIcon } from "../components/solar/index.tsx";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

const OPEN_STORAGE_KEY = "goat2:sidebar:open-project-artifacts";

function readOpen(): ReadonlySet<string> {
  try {
    const raw = window.localStorage.getItem(OPEN_STORAGE_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return new Set(Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

function writeOpen(open: ReadonlySet<string>) {
  try {
    if (open.size === 0) window.localStorage.removeItem(OPEN_STORAGE_KEY);
    else window.localStorage.setItem(OPEN_STORAGE_KEY, JSON.stringify([...open]));
  } catch {
    // Storage can be unavailable (private windows); the row still opens for this session.
  }
}

export interface SidebarArtifactEntry {
  readonly artifact: ArtifactRecord;
  readonly machine: MachineRef | null;
}

/** Where a group's artifacts are: a machine (null: this one) and the projects on it that the group shows. */
export interface SidebarArtifactTarget {
  readonly machine: MachineRef | null;
  readonly projectIds: readonly string[];
}

/** Rows an open group shows; the rest are on the Artifacts page. */
const ROWS = 5;
const NO_FILTER: ArtifactLibraryFilter = {};

/**
 * The group's artifacts: how many there are and, once open, the newest. A machine with the library answers one count
 * request for all its projects, which every group shares, and one page per project of an open group. A machine without
 * it has its list read, up to its newest 2,000.
 */
function useProjectArtifacts(client: HostClient | null, targets: readonly SidebarArtifactTarget[], open: boolean) {
  const feed = useArtifactsFeed(client);
  const ready = feed.known && feed.available;
  const served = ready ? targets.filter((target) => servesArtifactLibrary(feed, target.machine)) : [];
  const counts = useArtifactFacets(client, served.map((target) => ({ machine: target.machine, filter: NO_FILTER })));
  const answering: SidebarArtifactTarget[] = [];
  const countOf = new Map<SidebarArtifactTarget, readonly ArtifactFacetCount[]>();
  counts.forEach((view, i) => {
    const target = served[i];
    if (!target || isOutdated(view)) return;
    answering.push(target);
    countOf.set(target, view.facets?.byProject ?? []);
  });
  // The host counts the 50 largest projects; a smaller one is counted by itself.
  const small = answering.flatMap((target) => {
    const listed = countOf.get(target) ?? [];
    if (listed.length < ARTIFACT_LIBRARY_PROJECT_FACETS) return [];
    return target.projectIds.filter((id) => !listed.some((one) => one.value === id)).map((projectId) => ({ machine: target.machine, filter: { projectId } }));
  });
  const smallCounts = useArtifactFacets(client, small);
  const windows = answering.flatMap((target) => target.projectIds.map((projectId) => ({ machine: target.machine, source: librarySource({ projectId }, "updated", ROWS) })));
  const pages = useArtifactWindows(client, open ? windows : []);

  const listing = ready ? targets.filter((target) => !answering.includes(target)) : [];
  const lists = useArtifactScopes(client, listing.map((target) => target.machine)).scopes;
  const listed = listing.flatMap(({ machine, projectIds }) => (lists[artifactsScopeKey(machine)]?.artifacts ?? [])
    .filter((artifact) => artifact.projectId !== undefined && projectIds.includes(artifact.projectId) && artifact.archivedAtMs === undefined)
    .map((artifact) => ({ artifact, machine })));

  const counted = answering.reduce((sum, target) => sum + (countOf.get(target) ?? []).reduce((n, one) => n + (target.projectIds.includes(one.value) ? one.count : 0), 0), 0);
  const entries = pages.flatMap((page, i) => page.artifacts.map((artifact): SidebarArtifactEntry => ({ artifact, machine: windows[i]?.machine ?? null })));
  return {
    count: listed.length + counted + smallCounts.reduce((sum, one) => sum + (one.facets?.total ?? 0), 0),
    entries: [...entries, ...listed].sort((a, b) => b.artifact.updatedAtMs - a.artifact.updatedAtMs).slice(0, ROWS),
    loading: pages.some((page) => page.status === "loading"),
  };
}

/** Opens an artifact where the person is: the active thread's right panel, else the Artifacts destination. */
export function openSidebarArtifact(entry: SidebarArtifactEntry, activeThreadId: string | null) {
  if (activeThreadId) {
    useRightPanelStore.getState().openArtifact(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(activeThreadId)), {
      artifactId: entry.artifact.artifactId,
      machine: entry.machine,
      title: entry.artifact.title,
    });
    return;
  }
  openInArtifacts({ artifactId: entry.artifact.artifactId, machine: entry.machine, title: entry.artifact.title });
}

export function SidebarProjectArtifacts(props: {
  readonly groupKey: string;
  readonly targets: readonly SidebarArtifactTarget[];
  readonly activeThreadId: string | null;
}) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const [openKeys, setOpenKeys] = useState<ReadonlySet<string>>(() => (typeof window === "undefined" ? new Set() : readOpen()));
  const open = openKeys.has(props.groupKey);
  const { count, entries, loading } = useProjectArtifacts(client, props.targets, open);
  if (count === 0) return null;
  const toggle = () => {
    setOpenKeys((current) => {
      const next = new Set(current);
      if (next.has(props.groupKey)) next.delete(props.groupKey); else next.add(props.groupKey);
      writeOpen(next);
      return next;
    });
  };
  return (
    <li className="mx-0.5 list-none" data-project-artifacts={props.groupKey}>
      <button
        type="button"
        aria-expanded={open}
        data-project-artifacts-toggle={props.groupKey}
        onClick={toggle}
        className="flex h-7 w-full cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-xs text-sidebar-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
      >
        <ChevronRightIcon aria-hidden="true" className={"size-3 shrink-0 " + (open ? "rotate-90" : "")} />
        <ArtifactsIcon size={12} />
        <span className="min-w-0 flex-1 truncate tabular-nums">{webT("artifacts.sidebar.section", { count })}</span>
      </button>
      {open ? (
        <ul role="presentation" className="flex flex-col gap-px pl-4">
          {entries.length === 0 && loading ? <li role="status" className="h-7 px-2 text-xs/7 text-sidebar-muted-foreground">{webT("artifacts.list.loading")}</li> : null}
          {entries.map((entry) => (
            <li key={(entry.machine?.nodeId ?? "") + ":" + entry.artifact.artifactId} className="artifact-list-select-row list-none">
              <button
                type="button"
                data-sidebar-artifact={entry.artifact.artifactId}
                onClick={() => openSidebarArtifact(entry, props.activeThreadId)}
                className="flex h-7 w-full cursor-pointer items-center gap-1.5 rounded-md px-2 text-left text-xs text-sidebar-foreground/90 hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
              >
                <span className="shrink-0 text-sidebar-muted-foreground"><ArtifactKindIcon kind={entry.artifact.kind} size={12} /></span>
                <span className="min-w-0 flex-1 truncate">{entry.artifact.title}</span>
                {entry.artifact.starred ? <span className="artifact-star-indicator" data-artifact-star-indicator=""><ArtifactStarIcon filled size={12} /></span> : null}
                <span className="shrink-0 tabular-nums text-sidebar-muted-foreground">{webT("artifacts.viewer.version", { version: entry.artifact.latestVersion })}</span>
              </button>
              {client ? <ArtifactQuickActions client={client} artifact={entry.artifact} machine={entry.machine} confirmDelete={confirmWithDialogFallback} /> : null}
            </li>
          ))}
          {count > ROWS ? <li><button type="button" data-sidebar-artifacts-all="" className="flex h-7 w-full cursor-pointer items-center rounded-md px-2 text-left text-xs text-sidebar-muted-foreground hover:bg-sidebar-accent" onClick={openArtifactsStudio}>{webT("artifacts.sidebar.viewAll", { count })}</button></li> : null}
        </ul>
      ) : null}
    </li>
  );
}
