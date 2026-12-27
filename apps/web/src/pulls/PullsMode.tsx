// Dedicated full-screen Pull Requests mode (`mode: "pulls"`, `/pull-requests`).
// Pairs the unified resizable PullsSidebar with GOAT 1's Pulls workspace in the main floating well.
import { useEffect, useRef, useState, type ReactNode } from "react";
import type { Project, PullRequestInvolvement, PullRequestListState } from "@goat2/contracts-rs";
import {
  setV1Location,
  SidebarResizeHandle,
  useThreadSidebarWidth,
  V1Boundary,
  V1PullRequestsScreen,
} from "../surfaces.ts";
import * as P from "../paper/parts.tsx";
import { RAIL_WIDTH, useTitlebarLeftLayout } from "../shell/TopBar.tsx";
import { canGoBackInUiHistory } from "../ui-state/history.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  activePullsSidebarProjects,
  PullsSidebar,
  type IssuesSidebarStatusPreset,
  type PullsSidebarStatusPreset,
} from "./PullsSidebar.tsx";
import "../motion/microMotion.css";

const PULL_REQUEST_FILTERS_STORAGE_KEY = "goat2.pullRequests.preferences";

interface SyncedPullsSidebarState {
  readonly query: string;
  readonly projectId: string;
  readonly state: PullRequestListState;
  readonly involvement: PullRequestInvolvement;
  readonly draft: "all" | "only" | "hide";
  readonly review: "all" | "approved" | "changes-requested" | "review-required" | "none";
  readonly checks: "all" | "passing" | "failing" | "pending";
}

const DEFAULT_SIDEBAR_FILTERS: SyncedPullsSidebarState = {
  query: "",
  projectId: "",
  state: "open",
  involvement: "all",
  draft: "all",
  review: "all",
  checks: "all",
};

function readInitialSidebarFilters(): SyncedPullsSidebarState {
  if (typeof window === "undefined") return DEFAULT_SIDEBAR_FILTERS;
  try {
    const raw = window.localStorage.getItem(PULL_REQUEST_FILTERS_STORAGE_KEY);
    if (!raw) return DEFAULT_SIDEBAR_FILTERS;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return DEFAULT_SIDEBAR_FILTERS;
    const s = parsed as Record<string, unknown>;
    return {
      query: typeof s.query === "string" ? s.query : "",
      projectId: typeof s.projectId === "string" ? s.projectId : "",
      state:
        s.state === "all" || s.state === "open" || s.state === "closed" || s.state === "merged"
          ? s.state
          : "open",
      involvement:
        s.involvement === "all" || s.involvement === "reviewing" || s.involvement === "authored"
          ? s.involvement
          : "all",
      draft: s.draft === "all" || s.draft === "only" || s.draft === "hide" ? s.draft : "all",
      review:
        s.review === "all" ||
        s.review === "approved" ||
        s.review === "changes-requested" ||
        s.review === "review-required" ||
        s.review === "none"
          ? s.review
          : "all",
      checks:
        s.checks === "all" ||
        s.checks === "passing" ||
        s.checks === "failing" ||
        s.checks === "pending"
          ? s.checks
          : "all",
    };
  } catch {
    return DEFAULT_SIDEBAR_FILTERS;
  }
}

export function derivePullsSidebarStatus(
  filters: Pick<SyncedPullsSidebarState, "state" | "involvement" | "draft" | "review" | "checks">,
): PullsSidebarStatusPreset | null {
  if (filters.state !== "open") return null;
  if (
    filters.involvement === "reviewing" &&
    filters.draft === "all" &&
    filters.review === "all" &&
    filters.checks === "all"
  ) {
    return "needs-review";
  }
  if (
    filters.involvement === "all" &&
    filters.draft === "hide" &&
    filters.review === "approved" &&
    filters.checks === "passing"
  ) {
    return "ready";
  }
  if (
    filters.involvement === "all" &&
    filters.draft === "all" &&
    filters.review === "all" &&
    filters.checks === "all"
  ) {
    return "all-open";
  }
  return null;
}

export function statusPresetToFilterPatch(
  preset: PullsSidebarStatusPreset,
): Partial<SyncedPullsSidebarState> {
  if (preset === "needs-review") {
    return {
      state: "open",
      involvement: "reviewing",
      draft: "all",
      review: "all",
      checks: "all",
    };
  }
  if (preset === "ready") {
    return {
      state: "open",
      involvement: "all",
      draft: "hide",
      review: "approved",
      checks: "passing",
    };
  }
  return {
    state: "open",
    involvement: "all",
    draft: "all",
    review: "all",
    checks: "all",
  };
}

export interface PullsModeProps {
  readonly top: ReactNode;
  readonly rail: ReactNode;
  readonly projects: ReadonlyArray<Pick<Project, "id" | "title" | "workspaceRoot" | "archivedAt" | "deletedAt">>;
  readonly projectsUnavailable: string | null;
  /** False until the host has listed its projects. */
  readonly projectsLoaded?: boolean | undefined;
  readonly onRetryProjects?: (() => void) | undefined;
  readonly onExit: () => void;
  readonly onOpenSourceControl?: (() => void) | undefined;
  /** Optional shell sidebar wrapper (e.g. App.tsx `wrapFrameSidebar`) for responsive overlay & resize. */
  readonly wrapSidebar?: ((content: ReactNode) => ReactNode) | undefined;
}

export function PullsMode({
  top,
  rail,
  projects,
  projectsUnavailable,
  projectsLoaded = true,
  onRetryProjects,
  onExit,
  onOpenSourceControl,
  wrapSidebar,
}: PullsModeProps) {
  const sidebarSearchRef = useRef<HTMLInputElement | null>(null);
  const titlebarLayout = useTitlebarLeftLayout();
  const sidebarWidth = useThreadSidebarWidth({
    insetLeft: titlebarLayout.insetLeft,
    railWidth: RAIL_WIDTH,
  });

  const [syncState, setSyncState] = useState<{
    readonly filters: SyncedPullsSidebarState;
    readonly externalVersion: number;
    readonly externalFilters: Partial<SyncedPullsSidebarState>;
  }>(() => ({
    filters: readInitialSidebarFilters(),
    externalVersion: 0,
    externalFilters: {},
  }));
  const [submitVersion, setSubmitVersion] = useState(0);
  const [showIssues, setShowIssues] = useState(false);
  const [issueStatus, setIssueStatus] = useState<{ readonly state: "open" | "closed"; readonly assigned: boolean }>({ state: "open", assigned: false });
  const syncedFilters = syncState.filters;

  const sidebarProjects = activePullsSidebarProjects(projects);
  const effectiveProjectId = sidebarProjects.some((p) => p.id === syncedFilters.projectId)
    ? syncedFilters.projectId
    : "";

  const applySidebarPatch = (patch: Partial<SyncedPullsSidebarState>) => {
    setSyncState((prev) => {
      const nextFilters = { ...prev.filters, ...patch };
      return {
        filters: nextFilters,
        externalVersion: prev.externalVersion + 1,
        externalFilters: nextFilters,
      };
    });
  };

  // ratchet-allow react-effect-hooks -- syncs lifted v1 location to /pull-requests while Pulls mode is mounted
  useEffect(() => {
    setV1Location({ pathname: "/pull-requests", search: {} });
    return () => setV1Location({ pathname: "/settings/providers", search: {} });
  }, []);

  // ratchet-allow react-effect-hooks -- mirrors GOAT 1 AppSidebarLayout unclaimed Escape leaving /pull-requests via history back
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat || isImeComposingEvent(event) || event.key !== "Escape") {
        return;
      }
      if (
        document.querySelector(
          '[role="dialog"], [data-command-palette-open="true"], [data-popup][data-open], [data-pulls-detail-pane]',
        )
      ) {
        return;
      }
      event.preventDefault();
      if (document.activeElement instanceof HTMLElement) {
        document.activeElement.blur();
      }
      if (canGoBackInUiHistory()) {
        window.history.back();
        return;
      }
      onExit();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onExit]);

  const sidebarContent = (
    <PullsSidebar
      searchQuery={syncedFilters.query}
      activeStatus={derivePullsSidebarStatus(syncedFilters)}
      // Issues are listed one repository at a time: the first until one is chosen.
      selectedProjectId={showIssues ? effectiveProjectId || (sidebarProjects[0]?.id ?? "") : effectiveProjectId}
      issues={showIssues ? {
        activeStatus: issueStatus.state === "open" ? (issueStatus.assigned ? "assigned" : "open") : issueStatus.assigned ? null : "closed",
        onSelectStatus: (preset: IssuesSidebarStatusPreset) => setIssueStatus({ state: preset === "closed" ? "closed" : "open", assigned: preset === "assigned" }),
      } : undefined}
      projects={sidebarProjects}
      projectsUnavailable={projectsUnavailable}
      projectsLoaded={projectsLoaded}
      searchInputRef={sidebarSearchRef}
      onSearchQueryChange={(query) => applySidebarPatch({ query })}
      onSearchSubmit={() => setSubmitVersion((v) => v + 1)}
      onSelectStatus={(preset) => applySidebarPatch(statusPresetToFilterPatch(preset))}
      onSelectProject={(projectId) => applySidebarPatch({ projectId })}
      onOpenSourceControl={onOpenSourceControl}
    />
  );

  const sidebar = wrapSidebar ? (
    wrapSidebar(sidebarContent)
  ) : (
    <div data-resizable-sidebar="">
      {sidebarContent}
      <SidebarResizeHandle
        width={sidebarWidth.width}
        minWidth={sidebarWidth.minWidth}
        maxWidth={sidebarWidth.maxWidth}
        onCommitWidth={sidebarWidth.setWidth}
        onReset={sidebarWidth.resetWidth}
      />
    </div>
  );

  return (
    <P.Frame
      top={top}
      rail={rail}
      sidebar={sidebar}
      main={
        <V1Boundary
          data-pulls-main=""
          data-goat-view-enter=""
          style={{
            display: "flex",
            flex: 1,
            flexDirection: "column",
            minHeight: 0,
            height: "100%",
          }}
        >
          <V1PullRequestsScreen
            projects={projects}
            projectsUnavailable={projectsUnavailable}
            projectsLoaded={projectsLoaded}
            onRetryProjects={onRetryProjects}
            externalFilters={syncState.externalFilters}
            externalFiltersVersion={syncState.externalVersion}
            externalSubmitVersion={submitVersion}
            hideToolbarSearch
            externalSearchInputRef={sidebarSearchRef}
            issues={{
              shown: showIssues,
              onShownChange: setShowIssues,
              filters: { projectId: effectiveProjectId, query: syncedFilters.query, ...issueStatus },
              onFiltersChange: ({ projectId, query, state, assigned }) => {
                setIssueStatus({ state, assigned });
                if (projectId !== effectiveProjectId || query !== syncedFilters.query) applySidebarPatch({ projectId, query });
              },
            }}
            onFiltersChange={(next) =>
              setSyncState((prev) => ({
                ...prev,
                filters: {
                  query: next.query,
                  projectId: next.projectId,
                  state: next.state,
                  involvement: next.involvement,
                  draft: next.draft,
                  review: next.review,
                  checks: next.checks,
                },
                externalFilters: {},
              }))
            }
          />
        </V1Boundary>
      }
    />
  );
}
