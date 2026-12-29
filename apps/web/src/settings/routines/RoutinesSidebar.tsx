import { useRef } from "react";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import * as P from "../../paper/parts.tsx";
import { getRoutinesCopy } from "./copy.ts";
import type { RoutinesLoadState } from "./useRoutinesController.ts";
import {
  formatRoutineSchedule,
  type RoutineEntry,
  type RoutineScheduleType,
  type RoutineStatusFilter,
  type RoutineSummaryCounts,
} from "./types.ts";
import { routineCountText, routinesEmptyTitle } from "./RoutinesComputersView.tsx";
import type { RoutinesScope } from "./useRoutinesComputers.tsx";
import "./routines.css";

const STATUS_FILTERS: readonly RoutineStatusFilter[] = ["active", "paused", "all", "failed"];

export interface RoutinesSidebarProps {
  readonly routines: readonly RoutineEntry[];
  readonly filteredRoutines: readonly RoutineEntry[];
  readonly loadState: RoutinesLoadState;
  readonly summary: RoutineSummaryCounts;
  readonly statusFilter: RoutineStatusFilter;
  readonly searchQuery: string;
  readonly selectedRoutineId: string | null;
  readonly createOpen: boolean;
  readonly canCreate: boolean;
  readonly onStatusFilterChange: (filter: RoutineStatusFilter) => void;
  readonly onSearchQueryChange: (query: string) => void;
  readonly onSelectRoutine: (id: string | null) => void;
  readonly onNewRoutine: () => void;
  readonly onClearFilters: () => void;
  readonly onRetry: () => void;
  readonly scope?: RoutinesScope | null;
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
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M18 6 6 18M6 6l12 12" />
    </svg>
  );
}

function PlusIcon() {
  return (
    <svg
      width="15"
      height="15"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M12 5v14M5 12h14" />
    </svg>
  );
}

function ScheduleIcon({ type }: { readonly type: RoutineScheduleType }) {
  if (type === "webhook") {
    return (
      <svg
        width="12"
        height="12"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
        focusable="false"
        style={{ flexShrink: 0 }}
      >
        <path d="M10 13a5 5 0 0 0 7.54.54l2-2a5 5 0 0 0-7.07-7.07l-1.15 1.15" />
        <path d="M14 11a5 5 0 0 0-7.54-.54l-2 2a5 5 0 0 0 7.07 7.07l1.14-1.14" />
      </svg>
    );
  }
  if (type === "fixed_time") {
    return (
      <svg
        width="12"
        height="12"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
        focusable="false"
        style={{ flexShrink: 0 }}
      >
        <rect x="3" y="4" width="18" height="17" rx="2" />
        <path d="M16 2v4M8 2v4M3 10h18" />
      </svg>
    );
  }
  return (
    <svg
      width="12"
      height="12"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      style={{ flexShrink: 0 }}
    >
      <circle cx="12" cy="12" r="9" />
      <path d="M12 7v5l3 2" />
    </svg>
  );
}

function routineDotVariant(routine: RoutineEntry): "failed" | "running" | "active" | "paused" {
  if (routine.lastRunStatus === "failed") return "failed";
  if (routine.lastRunStatus === "running") return "running";
  return routine.enabled ? "active" : "paused";
}

export function RoutinesSidebar({
  routines,
  filteredRoutines,
  loadState,
  summary,
  statusFilter,
  searchQuery,
  selectedRoutineId,
  createOpen,
  canCreate,
  onStatusFilterChange,
  onSearchQueryChange,
  onSelectRoutine,
  onNewRoutine,
  onClearFilters,
  onRetry,
  scope = null,
}: RoutinesSidebarProps) {
  const locale = useWebLocale();
  const webT = useWebT();
  const copy = getRoutinesCopy(locale);
  const searchInputRef = useRef<HTMLInputElement>(null);

  const filterCounts: Readonly<Record<RoutineStatusFilter, number>> = {
    all: summary.total,
    active: summary.active,
    paused: summary.paused,
    failed: summary.failed,
  };

  const noActive = statusFilter === "active" && summary.active === 0 && !searchQuery.trim();
  const errorMessage =
    loadState.kind === "disconnected"
      ? loadState.message ?? copy.disconnectedTitle
      : loadState.kind === "unavailable"
        ? loadState.message ?? copy.unavailableTitle
        : loadState.kind === "error"
          ? loadState.message ?? copy.errorTitle
          : null;

  return (
    <P.Sidebar>
      <nav
        data-routines-sidebar=""
        aria-label={webT("routines.sidebar.aria")}
        style={{ display: "contents" }}
      >
        <div className="rt-sb-header-row" data-routines-sidebar-header="">
          <div className="rt-sb-search">
            <span className="rt-sb-search-icon">
              <SearchIcon />
            </span>
            <input
              ref={searchInputRef}
              type="search"
              className="rt-sb-search-input"
              data-routines-sidebar-search=""
              aria-label={webT("routines.sidebar.searchAria")}
              placeholder={webT("routines.sidebar.searchPlaceholder")}
              value={searchQuery}
              onChange={(event) => onSearchQueryChange(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Escape" && searchQuery.length > 0) {
                  event.preventDefault();
                  event.stopPropagation();
                  onSearchQueryChange("");
                }
              }}
            />
            {searchQuery.length > 0 ? (
              <button
                type="button"
                className="rt-sb-search-clear"
                aria-label={webT("routines.sidebar.clearSearch")}
                onClick={() => {
                  onSearchQueryChange("");
                  searchInputRef.current?.focus();
                }}
              >
                <ClearIcon />
              </button>
            ) : null}
          </div>
          <button
            type="button"
            className="rt-sb-icon-btn"
            data-routines-sidebar-new=""
            aria-label={webT("routines.sidebar.newRoutineAria")}
            aria-pressed={createOpen}
            disabled={!canCreate}
            onClick={onNewRoutine}
          >
            <PlusIcon />
          </button>
        </div>

        <div className="rt-sb-section-header">
          <span className="rt-sb-section-label">{webT("routines.sidebar.statusHeading")}</span>
        </div>
        <div
          role="tablist"
          aria-label={copy.statusFilterLabel}
          data-routines-sidebar-filters=""
          className="rt-sb-filter-group"
        >
          {STATUS_FILTERS.map((filterItem) => {
            const active = statusFilter === filterItem;
            const count = filterCounts[filterItem];
            return (
              <button
                key={filterItem}
                type="button"
                role="tab"
                aria-selected={active}
                data-routines-sidebar-filter={filterItem}
                className="rt-sb-filter-btn"
                onClick={() => onStatusFilterChange(filterItem)}
              >
                <span className="rt-sb-filter-label">
                  <span>{copy.statusFilters[filterItem]}</span>
                </span>
                <span
                  data-routines-sidebar-count={filterItem}
                  className={
                    filterItem === "failed" && loadState.kind === "ready" && count > 0
                      ? "rt-sb-count rt-sb-count--danger"
                      : "rt-sb-count"
                  }
                >
                  {/* Only an answered list has counts. */}
                  {loadState.kind === "ready" ? routineCountText(count, loadState.computers) : null}
                </span>
              </button>
            );
          })}
        </div>

        <div className="rt-sb-section-header">
          <span className="rt-sb-section-label">{webT("routines.sidebar.listHeading")}</span>
          {selectedRoutineId !== null ? (
            <button
              type="button"
              className="rt-sb-section-action"
              data-routines-sidebar-show-all=""
              onClick={onClearFilters}
            >
              {webT("routines.sidebar.allRoutines")}
            </button>
          ) : null}
        </div>

        <div className="rt-sb-list-scroll" data-routines-sidebar-list="">
          {loadState.kind === "loading" ? (
            <div
              role="status"
              aria-live="polite"
              aria-label={webT("routines.sidebar.loadingLabel")}
              data-routines-sidebar-loading=""
              style={{ display: "flex", flexDirection: "column", gap: 6, padding: "4px 2px" }}
            >
              {[0, 1, 2].map((index) => (
                <div key={index} aria-hidden="true" className="rt-sb-skeleton-row" />
              ))}
            </div>
          ) : errorMessage !== null ? (
            <div role="alert" data-routines-sidebar-error="" className="rt-sb-state-box">
              <p className="rt-sb-state-text">{errorMessage}</p>
              <button
                type="button"
                className="rt-sb-state-btn"
                data-routines-sidebar-retry=""
                onClick={onRetry}
              >
                {copy.retryButton}
              </button>
            </div>
          ) : routines.length === 0 ? (
            <div data-routines-sidebar-empty="" className="rt-sb-state-box">
              <p className="rt-sb-state-text">
                {routinesEmptyTitle(scope, loadState.kind === "ready" ? loadState.computers ?? [] : [], webT) ?? webT("routines.sidebar.emptyTitle")}
              </p>
              {!createOpen ? (
                <button
                  type="button"
                  className="rt-sb-state-btn"
                  data-routines-sidebar-empty-create=""
                  onClick={onNewRoutine}
                >
                  {copy.createRoutineButton}
                </button>
              ) : null}
            </div>
          ) : filteredRoutines.length === 0 ? (
            <div data-routines-sidebar-filtered-empty="" className="rt-sb-state-box">
              <p className="rt-sb-state-text">{noActive ? webT("settings.routines.noActive") : webT("routines.sidebar.filteredEmptyTitle")}</p>
              <button
                type="button"
                className="rt-sb-state-btn"
                data-routines-sidebar-clear-filters=""
                onClick={noActive ? () => onStatusFilterChange("paused") : onClearFilters}
              >
                {noActive ? webT("settings.routines.viewPaused", { count: summary.paused }) : copy.clearFiltersButton}
              </button>
            </div>
          ) : (
            <ul className="rt-sb-list" aria-label={webT("routines.sidebar.listAria")}>
              {filteredRoutines.map((routine) => {
                const selected = selectedRoutineId === routine.id && !createOpen;
                const dotVariant = routineDotVariant(routine);
                const cadence = formatRoutineSchedule(routine.schedule, locale);
                return (
                  <li key={routine.id}>
                    <button
                      type="button"
                      className="rt-sb-item-btn"
                      data-routine-sidebar-item={routine.id}
                      data-selected={selected ? "true" : "false"}
                      aria-current={selected ? "true" : undefined}
                      onClick={() => onSelectRoutine(routine.id)}
                    >
                      <span className="rt-sb-item-top">
                        <span
                          aria-hidden="true"
                          data-routine-status-dot={dotVariant}
                          className={`rt-sb-dot rt-sb-dot--${dotVariant}`}
                        />
                        <span className="rt-sb-item-title">{routine.title}</span>
                        <span
                          data-routine-enabled={routine.enabled ? "on" : "off"}
                          className={
                            routine.enabled
                              ? "rt-sb-state-tag rt-sb-state-tag--on"
                              : "rt-sb-state-tag rt-sb-state-tag--off"
                          }
                        >
                          {routine.enabled
                            ? webT("routines.sidebar.stateOn")
                            : webT("routines.sidebar.stateOff")}
                        </span>
                      </span>
                      <span className="rt-sb-item-meta">
                        <ScheduleIcon type={routine.schedule.type} />
                        <span className="rt-sb-item-cadence">{cadence}</span>
                        {scope !== null && scope.computer === null && routine.computer ? (
                          <span className="rt-sb-item-computer" data-routine-sidebar-computer={routine.computer.nodeId}>{routine.computer.name}</span>
                        ) : null}
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </nav>
    </P.Sidebar>
  );
}
