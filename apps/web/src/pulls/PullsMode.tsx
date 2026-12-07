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
} from "@v1/surfaces";
import * as P from "../paper/parts.tsx";
import { RAIL_WIDTH, TITLEBAR_INSET_LEFT } from "../shell/TopBar.tsx";
import { canGoBackInUiHistory } from "../ui-state/history.ts";
import {
  activePullsSidebarProjects,
  PullsSidebar,
  type PullsSidebarStatusPreset,
} from "./PullsSidebar.tsx";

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
  onExit,
  onOpenSourceControl,
  wrapSidebar,
}: PullsModeProps) {
  const sidebarSearchRef = useRef<HTMLInputElement | null>(null);
  const sidebarWidth = useThreadSidebarWidth({
    insetLeft: TITLEBAR_INSET_LEFT,
    railWidth: RAIL_WIDTH,
  });

  const [syncedFilters, setSyncedFilters] = useState<SyncedPullsSidebarState>(readInitialSidebarFilters);
  const [externalPatch, setExternalPatch] = useState<{
    readonly version: number;
    readonly patch: Partial<SyncedPullsSidebarState>;
  }>({ version: 0, patch: {} });
  const [submitVersion, setSubmitVersion] = useState(0);

  const sidebarProjects = activePullsSidebarProjects(projects);
  const effectiveProjectId = sidebarProjects.some((p) => p.id === syncedFilters.projectId)
    ? syncedFilters.projectId
    : "";

  const applySidebarPatch = (patch: Partial<SyncedPullsSidebarState>) => {
    setSyncedFilters((prev) => ({ ...prev, ...patch }));
    setExternalPatch((prev) => ({
      version: prev.version + 1,
      patch,
    }));
  };

  // ratchet-allow react-effect-hooks -- syncs lifted v1 location to /pull-requests while Pulls mode is mounted
  useEffect(() => {
    setV1Location({ pathname: "/pull-requests", search: {} });
    return () => setV1Location({ pathname: "/settings/providers", search: {} });
  }, []);

  // ratchet-allow react-effect-hooks -- mirrors GOAT 1 AppSidebarLayout unclaimed Escape leaving /pull-requests via history back
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat || event.isComposing || event.key !== "Escape") {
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
      selectedProjectId={effectiveProjectId}
      projects={sidebarProjects}
      projectsUnavailable={projectsUnavailable}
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
            externalFilters={externalPatch.patch}
            externalFiltersVersion={externalPatch.version}
            externalSubmitVersion={submitVersion}
            hideToolbarSearch
            externalSearchInputRef={sidebarSearchRef}
            onFiltersChange={(next) =>
              setSyncedFilters({
                query: next.query,
                projectId: next.projectId,
                state: next.state,
                involvement: next.involvement,
                draft: next.draft,
                review: next.review,
                checks: next.checks,
              })
            }
          />
        </V1Boundary>
      }
    />
  );
}
