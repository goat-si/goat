// What the sidebar's organize popover (SidebarOrganizePopover.tsx) shows: Group By, Sort By (2-axis in Project mode), Archived
// Only and the advanced controls. A chunk of its own (deferredOrganizePanel.ts).
import {
  MAX_SIDEBAR_THREAD_PREVIEW_COUNT,
  MIN_SIDEBAR_THREAD_PREVIEW_COUNT,
  type SidebarProjectGroupingMode,
  type SidebarProjectSortOrder,
  type SidebarThreadSortOrder,
} from "@goat2/contracts/settings";
import { cn } from "~/lib/utils";
import { useWebT } from "../i18n/index.ts";
import { CheckIcon, ChevronDownIcon, ChevronRightIcon, MinusIcon, PlusIcon, RotateCcwIcon } from "../components/solar";
import { Switch } from "../components/ui/switch";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../components/ui/select";
import { updateClientSettings, useClientSettings } from "../hooks/useSettings";
import type { ExpandableSection, OrganizeUi, OrganizeUiPatch, SidebarOrganizePopoverProps } from "./SidebarOrganizePopover.tsx";
import { resetSidebarOrganizeToDefault, setSidebarArchivedOnly, setSidebarGroupMode, type SidebarGroupMode } from "./sidebarOrganizeState.ts";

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

export interface SidebarOrganizePanelProps extends SidebarOrganizePopoverProps, Omit<OrganizeUi, "open"> {
  readonly groupMode: SidebarGroupMode;
  readonly archivedOnly: boolean;
  readonly threadSortOrder: SidebarThreadSortOrder;
  readonly projectSortOrder: SidebarProjectSortOrder;
  readonly patchUi: (patch: OrganizeUiPatch) => void;
}

export function SidebarOrganizePanel(props: SidebarOrganizePanelProps) {
  const t = useWebT();
  const { groupMode, archivedOnly, threadSortOrder, projectSortOrder, openSection, advancedOpen } = props;
  const setOpen = (next: boolean) => props.patchUi({ open: next });
  const setOpenSection = (value: ExpandableSection | ((current: ExpandableSection) => ExpandableSection)) =>
    props.patchUi((current) => ({ openSection: typeof value === "function" ? value(current.openSection) : value }));
  const setAdvancedOpen = (value: boolean | ((current: boolean) => boolean)) =>
    props.patchUi((current) => ({ advancedOpen: typeof value === "function" ? value(current.advancedOpen) : value }));

  const projectGroupingMode = useClientSettings((s) => s.sidebarProjectGroupingMode);
  const previewCount = useClientSettings((s) => s.sidebarThreadPreviewCount);
  const sectionLimit = useClientSettings((s) => s.sidebarSectionThreadPreviewCount);
  // The Select's own null means "nothing picked", so Show all travels as 0.
  const sectionLimitOptions = Array.from({ length: MAX_SIDEBAR_THREAD_PREVIEW_COUNT + 1 }, (_, count) => ({
    value: count,
    label: count === 0 ? t("sidebar.organize.showAll") : String(count),
  }));

  const groupLabel = t(
    GROUP_OPTIONS.find((option) => option.value === groupMode)?.labelKey ??
      "sidebar.organize.group.goat",
  );
  const threadSortLabel = t(
    THREAD_SORT_OPTIONS.find((option) => option.value === threadSortOrder)?.labelKey ??
      "sidebar.organize.sort.lastActivity",
  );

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
    <div className="flex flex-col gap-0.5">
      {props.onMarkAllRead ? (
        <button
          type="button"
          data-organize-mark-all-read=""
          disabled={props.canMarkAllRead === false}
          onClick={() => {
            props.onMarkAllRead?.();
            setOpen(false);
          }}
          className="flex h-7 w-full cursor-pointer items-center gap-2 rounded-[calc(var(--radius-mark)+1px)] px-2 text-left text-xs text-popover-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] motion-reduce:transition-none disabled:pointer-events-none disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
        >
          <CheckIcon aria-hidden="true" className="size-3.5 shrink-0" />
          <span className="truncate">{t("ux.sidebar.markAllRead")}</span>
        </button>
      ) : null}
      {/* 1. Group By */}
      <button
        type="button"
        aria-expanded={openSection === "group-by"}
        data-organize-section="group-by"
        onClick={() => toggleSection("group-by")}
        className="flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-[calc(var(--radius-mark)+1px)] px-2 text-left text-xs font-medium text-popover-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
      >
        <span className="truncate">{t("sidebar.organize.groupBy")}</span>
        <span className="flex shrink-0 items-center gap-1 text-xs font-normal text-muted-foreground">
          <span>{groupLabel}</span>
          <ChevronRightIcon
            aria-hidden="true"
            className={cn(
              "size-3.5 transition-transform duration-150 motion-reduce:transition-none",
              openSection === "group-by" && "rotate-90",
            )}
          />
        </span>
      </button>

      {openSection === "group-by" ? (
        <div
          role="radiogroup"
          aria-label={t("sidebar.organize.groupBy")}
          className="my-0.5 flex flex-col gap-0.5 rounded-[calc(var(--radius-control)-2px)] bg-[var(--surface-code-well)] p-1"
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
                  "flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 text-left text-xs transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
                  selected ? "font-medium text-popover-foreground" : "text-muted-foreground",
                )}
              >
                <span className="flex min-w-0 items-center gap-1.5 truncate">
                  <span className="truncate">{t(option.labelKey)}</span>
                  {option.isDefault ? (
                    <span className="shrink-0 rounded-sm bg-[var(--goat2-overlay-kbd-bg)] px-1.5 py-0.5 text-xs font-normal leading-none text-muted-foreground">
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
        className="flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-[calc(var(--radius-mark)+1px)] px-2 text-left text-xs font-medium text-popover-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
      >
        <span className="truncate">{t("sidebar.organize.sortBy")}</span>
        <span className="flex shrink-0 items-center gap-1 text-xs font-normal text-muted-foreground">
          <span>{threadSortLabel}</span>
          <ChevronRightIcon
            aria-hidden="true"
            className={cn(
              "size-3.5 transition-transform duration-150 motion-reduce:transition-none",
              openSection === "sort-by" && "rotate-90",
            )}
          />
        </span>
      </button>

      {openSection === "sort-by" ? (
        <div className="my-0.5 flex flex-col gap-1.5 rounded-[calc(var(--radius-control)-2px)] bg-[var(--surface-code-well)] p-1">
          {groupMode === "project" ? (
            <>
              <div role="radiogroup" aria-label={t("sidebar.organize.sort.projectsSection")} className="flex flex-col gap-0.5">
                <span className="px-2 pt-0.5 pb-0.5 text-xs font-medium text-muted-foreground">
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
                        "flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 text-left text-xs transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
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
              <div className="mx-1 h-px bg-[var(--goat2-overlay-divider)]" />
            </>
          ) : null}

          <div role="radiogroup" aria-label={t("sidebar.organize.sort.threadsSection")} className="flex flex-col gap-0.5">
            <span className="px-2 pt-0.5 pb-0.5 text-xs font-medium text-muted-foreground">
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
                    "flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 text-left text-xs transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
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

      <div className="my-1 h-px bg-[var(--goat2-overlay-divider)]" />

      {/* 3. Archived Only */}
      <label className="flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-[calc(var(--radius-mark)+1px)] px-2 text-xs font-medium text-popover-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] motion-reduce:transition-none">
        <span className="truncate">{t("sidebar.organize.archivedOnly")}</span>
        <Switch
          size="sm"
          checked={archivedOnly}
          data-organize-archived-toggle=""
          aria-label={t("sidebar.organize.archivedOnly")}
          onCheckedChange={(checked) => setSidebarArchivedOnly(checked)}
        />
      </label>

      <div className="my-1 h-px bg-[var(--goat2-overlay-divider)]" />

      {/* 4. Advanced */}
      <button
        type="button"
        aria-expanded={advancedOpen}
        data-organize-section="advanced"
        onClick={() => setAdvancedOpen((current) => !current)}
        className="flex h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-[calc(var(--radius-mark)+1px)] px-2 text-left text-xs font-medium text-muted-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] hover:text-popover-foreground motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
      >
        <span className="truncate">{t("sidebar.organize.advanced")}</span>
        <ChevronDownIcon
          aria-hidden="true"
          className={cn(
            "size-3.5 shrink-0 transition-transform duration-150 motion-reduce:transition-none",
            advancedOpen && "rotate-180",
          )}
        />
      </button>

      {advancedOpen ? (
        <div className="mt-0.5 flex flex-col gap-2.5 border-t border-[var(--goat2-overlay-divider)] px-1 pt-2 pb-1">
          {/* Project grouping */}
          <div className="flex flex-col gap-1">
            <span className="px-1 text-xs font-medium text-muted-foreground">
              {t("sidebar.organize.projectGrouping")}
            </span>
            <div
              role="radiogroup"
              aria-label={t("sidebar.organize.projectGrouping")}
              className="goat2-segmented"
              data-fill=""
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
                    className="goat2-segment"
                  >
                    <span className="truncate">{t(option.labelKey)}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {/* Rows per project stepper (1-15) */}
          <div className="flex items-center justify-between gap-2 px-1">
            <span className="truncate text-xs font-medium text-muted-foreground">
              {t("sidebar.organize.rowsPerProject")}
            </span>
            <div className="flex items-center gap-1 rounded-[calc(var(--radius-control)-2px)] bg-[var(--surface-code-well)] p-0.5">
              <button
                type="button"
                data-organize-preview-dec=""
                aria-label={t("sidebar.organize.decreaseRows")}
                disabled={previewCount <= MIN_SIDEBAR_THREAD_PREVIEW_COUNT}
                onClick={() => handleStepPreviewCount(-1)}
                className="flex size-5 cursor-pointer items-center justify-center rounded-[calc(var(--radius-mark)-1px)] text-muted-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] hover:text-popover-foreground motion-reduce:transition-none disabled:pointer-events-none disabled:opacity-40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
              >
                <MinusIcon aria-hidden="true" className="size-3" />
              </button>
              <span
                data-organize-preview-value=""
                className="min-w-5 text-center text-xs font-medium tabular-nums text-popover-foreground"
              >
                {previewCount}
              </span>
              <button
                type="button"
                data-organize-preview-inc=""
                aria-label={t("sidebar.organize.increaseRows")}
                disabled={previewCount >= MAX_SIDEBAR_THREAD_PREVIEW_COUNT}
                onClick={() => handleStepPreviewCount(1)}
                className="flex size-5 cursor-pointer items-center justify-center rounded-[calc(var(--radius-mark)-1px)] text-muted-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] hover:text-popover-foreground motion-reduce:transition-none disabled:pointer-events-none disabled:opacity-40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
              >
                <PlusIcon aria-hidden="true" className="size-3" />
              </button>
            </div>
          </div>

          {/* Threads per top-level section (Show all, 1-15) */}
          <div className="flex items-center justify-between gap-2 px-1">
            <span className="truncate text-xs font-medium text-muted-foreground">
              {t("sidebar.organize.threadsPerSection")}
            </span>
            <Select
              items={sectionLimitOptions}
              value={sectionLimit ?? 0}
              onValueChange={(count) => {
                void updateClientSettings({ sidebarSectionThreadPreviewCount: count || null });
              }}
            >
              <SelectTrigger size="xs" variant="ghost" className="shrink-0 bg-[var(--surface-code-well)] font-medium tabular-nums text-popover-foreground" aria-label={t("sidebar.organize.threadsPerSection")}>
                <SelectValue />
              </SelectTrigger>
              <SelectPopup align="end" alignItemWithTrigger={false} className="max-h-64">
                {sectionLimitOptions.map((option) => (
                  <SelectItem key={option.value} value={option.value}>
                    {option.label}
                  </SelectItem>
                ))}
              </SelectPopup>
            </Select>
          </div>

          {/* Reset to GOAT default */}
          <button
            type="button"
            data-organize-reset=""
            onClick={handleReset}
            className="flex h-7 w-full cursor-pointer items-center justify-center gap-1.5 rounded-[calc(var(--radius-mark)+1px)] border border-[var(--goat2-overlay-border)] px-2 text-xs font-medium text-popover-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
          >
            <RotateCcwIcon aria-hidden="true" className="size-3 shrink-0" />
            <span className="truncate">{t("sidebar.organize.resetDefault")}</span>
          </button>
        </div>
      ) : null}
    </div>
  );
}
