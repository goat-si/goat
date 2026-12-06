// Unified sidebar organize popover triggered by SlidersHorizontalIcon in Row 2 of ThreadSidebarHeader.
// Consolidates Group By, Sort By (2-axis in Project mode), Archived Only, and Advanced sidebar controls.
import { useState } from "react";
import {
  MAX_SIDEBAR_THREAD_PREVIEW_COUNT,
  MIN_SIDEBAR_THREAD_PREVIEW_COUNT,
  type SidebarProjectGroupingMode,
  type SidebarProjectSortOrder,
  type SidebarThreadSortOrder,
} from "@goat/contracts/settings";
import { cn } from "~/lib/utils";
import { useWebT } from "../../../../i18n/index.ts";
import {
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  MinusIcon,
  PlusIcon,
  RotateCcwIcon,
  SlidersHorizontalIcon,
} from "../../../components/solar";
import { Popover, PopoverPopup, PopoverTrigger } from "../../../components/ui/popover";
import { SidebarMenuButton } from "../../../components/ui/sidebar";
import { Switch } from "../../../components/ui/switch";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { updateClientSettings, useClientSettings } from "../../hooks/useSettings";
import {
  isSidebarOrganizeNonDefault,
  resetSidebarOrganizeToDefault,
  resolveSidebarGroupMode,
  setSidebarArchivedOnly,
  setSidebarGroupMode,
  useSidebarArchivedOnly,
  useSidebarExtraGroupMode,
  type SidebarGroupMode,
} from "./sidebarOrganizeState.ts";

type ExpandableSection = "group-by" | "sort-by" | null;

export interface SidebarOrganizePopoverProps {
  /** Optional override when a parent explicitly controls GOAT/Project state (e.g. test harnesses). */
  readonly activityActive?: boolean | undefined;
  readonly onToggleActivity?: (() => void) | undefined;
  readonly activityShortcutLabel?: string | null | undefined;
}

const GROUP_OPTIONS: ReadonlyArray<{
  readonly value: SidebarGroupMode;
  readonly labelKey:
    | "sidebar.organize.group.goat"
    | "sidebar.organize.group.project"
    | "sidebar.organize.group.status"
    | "sidebar.organize.group.none";
  readonly isDefault?: boolean;
}> = [
  { value: "goat", labelKey: "sidebar.organize.group.goat", isDefault: true },
  { value: "project", labelKey: "sidebar.organize.group.project" },
  { value: "status", labelKey: "sidebar.organize.group.status" },
  { value: "none", labelKey: "sidebar.organize.group.none" },
];

const PROJECT_SORT_OPTIONS: ReadonlyArray<{
  readonly value: SidebarProjectSortOrder;
  readonly labelKey:
    | "sidebar.organize.sort.recentActivity"
    | "sidebar.organize.sort.created"
    | "sidebar.organize.sort.manualOrder";
}> = [
  { value: "updated_at", labelKey: "sidebar.organize.sort.recentActivity" },
  { value: "created_at", labelKey: "sidebar.organize.sort.created" },
  { value: "manual", labelKey: "sidebar.organize.sort.manualOrder" },
];

const THREAD_SORT_OPTIONS: ReadonlyArray<{
  readonly value: SidebarThreadSortOrder;
  readonly labelKey: "sidebar.organize.sort.lastActivity" | "sidebar.organize.sort.created";
}> = [
  { value: "updated_at", labelKey: "sidebar.organize.sort.lastActivity" },
  { value: "created_at", labelKey: "sidebar.organize.sort.created" },
];

const PROJECT_GROUPING_OPTIONS: ReadonlyArray<{
  readonly value: SidebarProjectGroupingMode;
  readonly labelKey:
    | "sidebar.organize.grouping.repository"
    | "sidebar.organize.grouping.repositoryPath"
    | "sidebar.organize.grouping.separate";
}> = [
  { value: "repository", labelKey: "sidebar.organize.grouping.repository" },
  { value: "repository_path", labelKey: "sidebar.organize.grouping.repositoryPath" },
  { value: "separate", labelKey: "sidebar.organize.grouping.separate" },
];

export function SidebarOrganizePopover(props: SidebarOrganizePopoverProps) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const [openSection, setOpenSection] = useState<ExpandableSection>(null);
  const [advancedOpen, setAdvancedOpen] = useState(false);

  const projectsSidebarEnabled = useClientSettings((s) => s.projectsSidebarEnabled);
  const projectSortOrder = useClientSettings((s) => s.sidebarProjectSortOrder);
  const threadSortOrder = useClientSettings((s) => s.sidebarThreadSortOrder);
  const projectGroupingMode = useClientSettings((s) => s.sidebarProjectGroupingMode);
  const previewCount = useClientSettings((s) => s.sidebarThreadPreviewCount);

  const extraGroupMode = useSidebarExtraGroupMode();
  const archivedOnly = useSidebarArchivedOnly();

  const effectiveProjectsEnabled =
    !archivedOnly && props.activityActive !== undefined
      ? !props.activityActive
      : projectsSidebarEnabled;
  const groupMode = resolveSidebarGroupMode(effectiveProjectsEnabled, extraGroupMode);
  const nonDefault = isSidebarOrganizeNonDefault({
    groupMode,
    threadSortOrder,
    projectSortOrder,
    archivedOnly,
  });

  const groupLabel = t(
    GROUP_OPTIONS.find((option) => option.value === groupMode)?.labelKey ??
      "sidebar.organize.group.goat",
  );
  const threadSortLabel = t(
    THREAD_SORT_OPTIONS.find((option) => option.value === threadSortOrder)?.labelKey ??
      "sidebar.organize.sort.lastActivity",
  );

  const triggerLabel = t("sidebar.organize.triggerAria");
  const triggerTooltip = props.activityShortcutLabel
    ? `${t("sidebar.organize.tooltip")} (${props.activityShortcutLabel})`
    : t("sidebar.organize.tooltip");

  const handleSelectGroup = (next: SidebarGroupMode) => {
    if (
      !archivedOnly &&
      props.onToggleActivity &&
      ((groupMode === "goat" && next === "project") || (groupMode === "project" && next === "goat"))
    ) {
      props.onToggleActivity();
      return;
    }
    void setSidebarGroupMode(next);
  };

  const handleStepPreviewCount = (delta: number) => {
    const clamped = Math.min(
      MAX_SIDEBAR_THREAD_PREVIEW_COUNT,
      Math.max(MIN_SIDEBAR_THREAD_PREVIEW_COUNT, previewCount + delta),
    );
    if (clamped !== previewCount) {
      void updateClientSettings({ sidebarThreadPreviewCount: clamped });
    }
  };

  const handleReset = () => {
    if (!archivedOnly && props.onToggleActivity && groupMode === "project") {
      props.onToggleActivity();
    }
    void resetSidebarOrganizeToDefault();
  };

  const toggleSection = (section: Exclude<ExpandableSection, null>) => {
    setOpenSection((current) => (current === section ? null : section));
  };

  return (
    <Popover
      open={open}
      onOpenChange={(nextOpen) => {
        setOpen(nextOpen);
        if (!nextOpen) {
          setOpenSection(null);
          setAdvancedOpen(false);
        }
      }}
    >
      <Tooltip>
        <TooltipTrigger
          render={
            <PopoverTrigger
              render={
                <SidebarMenuButton
                  size="icon"
                  type="button"
                  aria-label={triggerLabel}
                  data-sidebar-organize-trigger=""
                  data-sidebar-activity-toggle=""
                  {...(nonDefault ? { "data-organize-active": "" } : {})}
                  className={cn(
                    "relative size-7 shrink-0",
                    open && "bg-sidebar-row-selected text-sidebar-foreground",
                  )}
                />
              }
            />
          }
        >
          <SlidersHorizontalIcon aria-hidden className="size-4" />
          {nonDefault ? (
            <span
              aria-hidden="true"
              data-sidebar-organize-indicator=""
              className="pointer-events-none absolute top-1 right-1 size-1.5 rounded-full bg-info ring-1 ring-sidebar"
            />
          ) : null}
          <span
            aria-hidden
            className="pointer-events-none absolute left-1/2 top-1/2 size-[max(100%,3rem)] -translate-1/2 pointer-fine:hidden"
          />
        </TooltipTrigger>
        <TooltipPopup side="top">{triggerTooltip}</TooltipPopup>
      </Tooltip>

      <PopoverPopup
        align="end"
        side="bottom"
        sideOffset={6}
        padding="none"
        data-sidebar-organize-popover=""
        aria-label={t("sidebar.organize.popoverAria")}
        className="w-[244px] p-1.5 text-xs"
      >
        <div className="flex flex-col gap-0.5">
          {/* 1. Group By */}
          <button
            type="button"
            aria-expanded={openSection === "group-by"}
            data-organize-section="group-by"
            onClick={() => toggleSection("group-by")}
            className="flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 text-left text-xs font-medium text-popover-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
          >
            <span className="truncate">{t("sidebar.organize.groupBy")}</span>
            <span className="flex shrink-0 items-center gap-1 text-[11px] font-normal text-muted-foreground">
              <span>{groupLabel}</span>
              <ChevronRightIcon
                aria-hidden="true"
                className={cn(
                  "size-3.5 transition-transform duration-150",
                  openSection === "group-by" && "rotate-90",
                )}
              />
            </span>
          </button>

          {openSection === "group-by" ? (
            <div
              role="radiogroup"
              aria-label={t("sidebar.organize.groupBy")}
              className="my-0.5 flex flex-col gap-0.5 rounded-md bg-muted/45 p-1"
            >
              {GROUP_OPTIONS.map((option) => {
                const selected = groupMode === option.value;
                return (
                  <button
                    key={option.value}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    data-organize-group={option.value}
                    onClick={() => handleSelectGroup(option.value)}
                    className={cn(
                      "flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-sm px-2 text-left text-xs transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
                      selected ? "font-medium text-popover-foreground" : "text-muted-foreground",
                    )}
                  >
                    <span className="flex min-w-0 items-center gap-1.5 truncate">
                      <span className="truncate">{t(option.labelKey)}</span>
                      {option.isDefault ? (
                        <span className="shrink-0 rounded bg-muted px-1 py-0.5 text-[10px] font-normal text-muted-foreground">
                          {t("sidebar.organize.group.defaultTag")}
                        </span>
                      ) : null}
                    </span>
                    {selected ? (
                      <CheckIcon aria-hidden="true" className="size-3.5 shrink-0 text-popover-foreground" />
                    ) : null}
                  </button>
                );
              })}
            </div>
          ) : null}

          {/* 2. Sort By */}
          <button
            type="button"
            aria-expanded={openSection === "sort-by"}
            data-organize-section="sort-by"
            onClick={() => toggleSection("sort-by")}
            className="flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 text-left text-xs font-medium text-popover-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
          >
            <span className="truncate">{t("sidebar.organize.sortBy")}</span>
            <span className="flex shrink-0 items-center gap-1 text-[11px] font-normal text-muted-foreground">
              <span>{threadSortLabel}</span>
              <ChevronRightIcon
                aria-hidden="true"
                className={cn(
                  "size-3.5 transition-transform duration-150",
                  openSection === "sort-by" && "rotate-90",
                )}
              />
            </span>
          </button>

          {openSection === "sort-by" ? (
            <div className="my-0.5 flex flex-col gap-1.5 rounded-md bg-muted/45 p-1">
              {groupMode === "project" ? (
                <>
                  <div role="radiogroup" aria-label={t("sidebar.organize.sort.projectsSection")} className="flex flex-col gap-0.5">
                    <span className="px-2 pt-0.5 pb-0.5 text-[10px] font-medium tracking-wide text-muted-foreground uppercase">
                      {t("sidebar.organize.sort.projectsSection")}
                    </span>
                    {PROJECT_SORT_OPTIONS.map((option) => {
                      const selected = projectSortOrder === option.value;
                      return (
                        <button
                          key={option.value}
                          type="button"
                          role="radio"
                          aria-checked={selected}
                          data-organize-project-sort={option.value}
                          onClick={() => {
                            void updateClientSettings({ sidebarProjectSortOrder: option.value });
                          }}
                          className={cn(
                            "flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-sm px-2 text-left text-xs transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
                            selected ? "font-medium text-popover-foreground" : "text-muted-foreground",
                          )}
                        >
                          <span className="truncate">{t(option.labelKey)}</span>
                          {selected ? (
                            <CheckIcon aria-hidden="true" className="size-3.5 shrink-0 text-popover-foreground" />
                          ) : null}
                        </button>
                      );
                    })}
                  </div>
                  <div className="mx-1 h-px bg-border/60" />
                </>
              ) : null}

              <div role="radiogroup" aria-label={t("sidebar.organize.sort.threadsSection")} className="flex flex-col gap-0.5">
                <span className="px-2 pt-0.5 pb-0.5 text-[10px] font-medium tracking-wide text-muted-foreground uppercase">
                  {t("sidebar.organize.sort.threadsSection")}
                </span>
                {THREAD_SORT_OPTIONS.map((option) => {
                  const selected = threadSortOrder === option.value;
                  return (
                    <button
                      key={option.value}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      data-organize-thread-sort={option.value}
                      onClick={() => {
                        void updateClientSettings({ sidebarThreadSortOrder: option.value });
                      }}
                      className={cn(
                        "flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-sm px-2 text-left text-xs transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
                        selected ? "font-medium text-popover-foreground" : "text-muted-foreground",
                      )}
                    >
                      <span className="truncate">{t(option.labelKey)}</span>
                      {selected ? (
                        <CheckIcon aria-hidden="true" className="size-3.5 shrink-0 text-popover-foreground" />
                      ) : null}
                    </button>
                  );
                })}
              </div>
            </div>
          ) : null}

          <div className="my-1 h-px bg-border/60" />

          {/* 3. Archived Only */}
          <label className="flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 text-xs font-medium text-popover-foreground transition-colors hover:bg-accent">
            <span className="truncate">{t("sidebar.organize.archivedOnly")}</span>
            <Switch
              size="sm"
              checked={archivedOnly}
              data-organize-archived-toggle=""
              aria-label={t("sidebar.organize.archivedOnly")}
              onCheckedChange={(checked) => setSidebarArchivedOnly(checked)}
            />
          </label>

          <div className="my-1 h-px bg-border/60" />

          {/* 4. Advanced */}
          <button
            type="button"
            aria-expanded={advancedOpen}
            data-organize-section="advanced"
            onClick={() => setAdvancedOpen((current) => !current)}
            className="flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 text-left text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-popover-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
          >
            <span className="truncate">{t("sidebar.organize.advanced")}</span>
            <ChevronDownIcon
              aria-hidden="true"
              className={cn(
                "size-3.5 shrink-0 transition-transform duration-150",
                advancedOpen && "rotate-180",
              )}
            />
          </button>

          {advancedOpen ? (
            <div className="mt-0.5 flex flex-col gap-2 rounded-md bg-muted/45 p-2">
              {/* Project grouping */}
              <div className="flex flex-col gap-1">
                <span className="text-[11px] font-medium text-muted-foreground">
                  {t("sidebar.organize.projectGrouping")}
                </span>
                <div
                  role="radiogroup"
                  aria-label={t("sidebar.organize.projectGrouping")}
                  className="grid grid-cols-3 gap-0.5 rounded-md bg-background/70 p-0.5 ring-1 ring-border/60"
                >
                  {PROJECT_GROUPING_OPTIONS.map((option) => {
                    const selected = projectGroupingMode === option.value;
                    return (
                      <button
                        key={option.value}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        data-organize-project-grouping={option.value}
                        onClick={() => {
                          void updateClientSettings({ sidebarProjectGroupingMode: option.value });
                        }}
                        className={cn(
                          "h-6 cursor-pointer truncate rounded-sm px-1 text-[11px] transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70",
                          selected
                            ? "bg-accent font-medium text-popover-foreground shadow-2xs"
                            : "text-muted-foreground hover:text-popover-foreground",
                        )}
                      >
                        {t(option.labelKey)}
                      </button>
                    );
                  })}
                </div>
              </div>

              {/* Rows per project stepper (1-15) */}
              <div className="flex items-center justify-between gap-2">
                <span className="truncate text-[11px] font-medium text-muted-foreground">
                  {t("sidebar.organize.rowsPerProject")}
                </span>
                <div className="flex items-center gap-1 rounded-md bg-background/70 p-0.5 ring-1 ring-border/60">
                  <button
                    type="button"
                    data-organize-preview-dec=""
                    aria-label={t("sidebar.organize.decreaseRows")}
                    disabled={previewCount <= MIN_SIDEBAR_THREAD_PREVIEW_COUNT}
                    onClick={() => handleStepPreviewCount(-1)}
                    className="flex size-5 cursor-pointer items-center justify-center rounded-xs text-muted-foreground transition-colors hover:bg-accent hover:text-popover-foreground disabled:pointer-events-none disabled:opacity-40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                  >
                    <MinusIcon aria-hidden="true" className="size-3" />
                  </button>
                  <span
                    data-organize-preview-value=""
                    className="min-w-5 text-center text-[11px] font-medium tabular-nums text-popover-foreground"
                  >
                    {previewCount}
                  </span>
                  <button
                    type="button"
                    data-organize-preview-inc=""
                    aria-label={t("sidebar.organize.increaseRows")}
                    disabled={previewCount >= MAX_SIDEBAR_THREAD_PREVIEW_COUNT}
                    onClick={() => handleStepPreviewCount(1)}
                    className="flex size-5 cursor-pointer items-center justify-center rounded-xs text-muted-foreground transition-colors hover:bg-accent hover:text-popover-foreground disabled:pointer-events-none disabled:opacity-40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                  >
                    <PlusIcon aria-hidden="true" className="size-3" />
                  </button>
                </div>
              </div>

              {/* Reset to GOAT default */}
              <button
                type="button"
                data-organize-reset=""
                onClick={handleReset}
                className="flex h-7 w-full cursor-pointer items-center justify-center gap-1.5 rounded-md border border-border/70 bg-background/80 px-2 text-[11px] font-medium text-popover-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
              >
                <RotateCcwIcon aria-hidden="true" className="size-3 shrink-0" />
                <span className="truncate">{t("sidebar.organize.resetDefault")}</span>
              </button>
            </div>
          ) : null}
        </div>
      </PopoverPopup>
    </Popover>
  );
}
