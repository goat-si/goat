import type { RefObject } from "react";
import type { Project } from "@goat2/contracts-rs";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import * as P from "../paper/parts.tsx";
import "./pulls.css";

export type PullsSidebarStatusPreset = "all-open" | "needs-review" | "ready";

export type IssuesSidebarStatusPreset = "open" | "closed" | "assigned";

export interface PullsSidebarProject {
  readonly id: string;
  readonly title: string;
  readonly workspaceRoot: string;
}

export interface PullsSidebarProps {
  readonly searchQuery: string;
  readonly activeStatus: PullsSidebarStatusPreset | null;
  readonly selectedProjectId: string;
  readonly projects: ReadonlyArray<PullsSidebarProject>;
  readonly projectsUnavailable: string | null;
  /** False until the host has listed its projects. */
  readonly projectsLoaded?: boolean | undefined;
  readonly searchInputRef?: RefObject<HTMLInputElement | null> | undefined;
  readonly onSearchQueryChange: (query: string) => void;
  readonly onSearchSubmit: () => void;
  readonly onSelectStatus: (status: PullsSidebarStatusPreset) => void;
  readonly onSelectProject: (projectId: string) => void;
  readonly onOpenSourceControl?: (() => void) | undefined;
  /** Set while the page lists issues: their own statuses, and no "all projects" (issues are read per repository). */
  readonly issues?: {
    readonly activeStatus: IssuesSidebarStatusPreset | null;
    readonly onSelectStatus: (status: IssuesSidebarStatusPreset) => void;
  } | undefined;
}

const STATUS_ITEMS: ReadonlyArray<{
  readonly id: PullsSidebarStatusPreset;
  readonly labelKey: WebTranslationKey;
}> = [
  { id: "all-open", labelKey: "pulls.sidebar.status.allOpen" },
  { id: "needs-review", labelKey: "pulls.sidebar.status.needsReview" },
  { id: "ready", labelKey: "pulls.sidebar.status.ready" },
];

const ISSUE_STATUS_ITEMS: ReadonlyArray<{
  readonly id: IssuesSidebarStatusPreset;
  readonly labelKey: WebTranslationKey;
  readonly icon: PullsSidebarStatusPreset;
}> = [
  { id: "open", labelKey: "pullRequestPanel.issuesOpen", icon: "all-open" },
  { id: "assigned", labelKey: "pullRequestPanel.issuesAssigned", icon: "needs-review" },
  { id: "closed", labelKey: "pullRequestPanel.issuesClosed", icon: "ready" },
];

function normalizeRoot(root: string): string {
  const trimmed = root.trim();
  return trimmed.length > 1 ? trimmed.replace(/\/+$/, "") : trimmed;
}

/** Active deduplicated projects for the Pulls sidebar, matching V1PullRequestsScreen's scope rules. */
export function activePullsSidebarProjects(
  projects: ReadonlyArray<Pick<Project, "id" | "title" | "workspaceRoot" | "archivedAt" | "deletedAt">>,
): ReadonlyArray<PullsSidebarProject> {
  const seen = new Set<string>();
  const out: PullsSidebarProject[] = [];
  for (const project of projects) {
    if (project.deletedAt != null || project.archivedAt != null) continue;
    const normalized = normalizeRoot(project.workspaceRoot);
    if (!normalized || seen.has(normalized)) continue;
    seen.add(normalized);
    out.push({
      id: project.id,
      title: project.title,
      workspaceRoot: project.workspaceRoot,
    });
  }
  return out;
}

function SearchIcon() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <circle cx="11" cy="11" r="7.5" />
      <path d="m20 20-3.8-3.8" />
    </svg>
  );
}

function ClearIcon() {
  return (
    <svg
      width="12"
      height="12"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M18 6 6 18M6 6l12 12" />
    </svg>
  );
}

function StatusIcon({ id }: { readonly id: PullsSidebarStatusPreset }) {
  if (id === "needs-review") {
    return (
      <svg
        width="14"
        height="14"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.7"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
        focusable="false"
      >
        <path d="M2 12s3.5-6.5 10-6.5S22 12 22 12s-3.5 6.5-10 6.5S2 12 2 12Z" />
        <circle cx="12" cy="12" r="2.5" />
      </svg>
    );
  }
  if (id === "ready") {
    return (
      <svg
        width="14"
        height="14"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.7"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
        focusable="false"
      >
        <circle cx="12" cy="12" r="9" />
        <path d="m8.5 12.2 2.4 2.4 4.8-5.1" />
      </svg>
    );
  }
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <circle cx="6" cy="6" r="2.5" />
      <circle cx="6" cy="18" r="2.5" />
      <circle cx="18" cy="18" r="2.5" />
      <path d="M6 8.5v7" />
      <path d="M18 15.5V9a3 3 0 0 0-3-3h-3" />
    </svg>
  );
}

function AllProjectsIcon() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d="m12 3 9 4.5-9 4.5-9-4.5L12 3Z" />
      <path d="m3 12 9 4.5 9-4.5" />
      <path d="m3 16.5 9 4.5 9-4.5" />
    </svg>
  );
}

function FolderIcon() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.65"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M3 7a2 2 0 0 1 2-2h4.2a2 2 0 0 1 1.6.8L12 7.5h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z" />
    </svg>
  );
}

function ChevronRightIcon() {
  return (
    <svg
      width="13"
      height="13"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d="m9 18 6-6-6-6" />
    </svg>
  );
}

export function PullsSidebar({
  searchQuery,
  activeStatus,
  selectedProjectId,
  projects,
  projectsUnavailable,
  projectsLoaded = true,
  searchInputRef,
  onSearchQueryChange,
  onSearchSubmit,
  onSelectStatus,
  onSelectProject,
  onOpenSourceControl,
  issues,
}: PullsSidebarProps) {
  const webT = useWebT();
  const statusItems = issues
    ? ISSUE_STATUS_ITEMS.map((item) => ({ ...item, active: issues.activeStatus === item.id, select: () => issues.onSelectStatus(item.id) }))
    : STATUS_ITEMS.map((item) => ({ ...item, icon: item.id, active: activeStatus === item.id, select: () => onSelectStatus(item.id) }));

  return (
    <P.Sidebar>
      <nav
        data-pulls-sidebar=""
        aria-label={webT(issues ? "pullRequestPanel.issues" : "pulls.sidebar.aria")}
        style={{ display: "contents" }}
      >
        <div className="pl-sb-header-row" data-pulls-sidebar-header="">
          <div className="pl-sb-search">
            <span className="pl-sb-search-icon">
              <SearchIcon />
            </span>
            <input
              ref={searchInputRef}
              type="search"
              className="pl-sb-search-input"
              data-pulls-sidebar-search=""
              aria-label={webT(issues ? "pullRequestPanel.issuesSearch" : "pulls.sidebar.searchAria")}
              placeholder={webT("pulls.sidebar.searchPlaceholder")}
              value={searchQuery}
              onChange={(event) => onSearchQueryChange(event.target.value)}
              onKeyDown={(event) => {
                if (isImeComposingEvent(event)) return;
                if (event.key === "Enter") {
                  onSearchSubmit();
                } else if (event.key === "Escape" && searchQuery.length > 0) {
                  event.preventDefault();
                  event.stopPropagation();
                  onSearchQueryChange("");
                }
              }}
            />
            {searchQuery.length > 0 ? (
              <button
                type="button"
                className="pl-sb-search-clear"
                data-pulls-sidebar-clear-search=""
                aria-label={webT("pulls.sidebar.clearSearch")}
                onClick={() => {
                  onSearchQueryChange("");
                  searchInputRef?.current?.focus();
                }}
              >
                <ClearIcon />
              </button>
            ) : null}
          </div>
        </div>

        <div className="pl-sb-section-label">{webT("pulls.sidebar.statusHeading")}</div>
        <div
          role="tablist"
          aria-label={webT(issues ? "pulls.sidebar.statusHeading" : "pulls.sidebar.statusGroupAria")}
          data-pulls-sidebar-status=""
          className="pl-sb-group"
        >
          {statusItems.map((item) => {
            const { active } = item;
            return (
              <button
                key={item.id}
                type="button"
                role="tab"
                aria-selected={active}
                data-pulls-sidebar-status-item={item.id}
                data-selected={active ? "true" : "false"}
                className="pl-sb-row-btn"
                onClick={item.select}
              >
                <span className="pl-sb-row-icon">
                  <StatusIcon id={item.icon} />
                </span>
                <span className="pl-sb-row-label">{webT(item.labelKey)}</span>
              </button>
            );
          })}
        </div>

        <div className="pl-sb-section-label">{webT("pulls.sidebar.projectsHeading")}</div>
        <div
          role="group"
          aria-label={webT(issues ? "pulls.sidebar.projectsHeading" : "pulls.sidebar.projectsGroupAria")}
          data-pulls-sidebar-projects=""
          className="pl-sb-projects-scroll"
        >
          {issues ? null : <button
            type="button"
            aria-pressed={selectedProjectId === ""}
            data-pulls-sidebar-project=""
            data-selected={selectedProjectId === "" ? "true" : "false"}
            className="pl-sb-row-btn"
            onClick={() => onSelectProject("")}
          >
            <span className="pl-sb-row-icon">
              <AllProjectsIcon />
            </span>
            <span className="pl-sb-row-label">{webT("pulls.sidebar.allProjects")}</span>
            {projects.length > 0 ? (
              <span className="pl-sb-row-count">{projects.length}</span>
            ) : null}
          </button>}

          {projectsUnavailable !== null ? (
            <div role="status" data-pulls-sidebar-projects-unavailable="" className="pl-sb-empty">
              {webT("pulls.sidebar.projectsUnavailable")}
            </div>
          ) : projects.length === 0 && !projectsLoaded ? null : projects.length === 0 ? (
            <div data-pulls-sidebar-projects-empty="" className="pl-sb-empty">
              {webT("pulls.sidebar.noProjects")}
            </div>
          ) : (
            projects.map((project) => {
              const active = selectedProjectId === project.id;
              return (
                <button
                  key={project.id}
                  type="button"
                  aria-pressed={active}
                  data-pulls-sidebar-project={project.id}
                  data-selected={active ? "true" : "false"}
                  className="pl-sb-row-btn"
                  onClick={() => onSelectProject(project.id)}
                >
                  <span className="pl-sb-row-icon">
                    <FolderIcon />
                  </span>
                  <span className="pl-sb-row-label">{project.title}</span>
                </button>
              );
            })
          )}
        </div>

        {onOpenSourceControl ? (
          <div className="pl-sb-footer">
            <button
              type="button"
              className="pl-sb-footer-link"
              data-pulls-sidebar-source-control=""
              onClick={onOpenSourceControl}
            >
              <span>{webT("pulls.sidebar.sourceControl")}</span>
              <ChevronRightIcon />
            </button>
          </div>
        ) : null}
      </nav>
    </P.Sidebar>
  );
}
