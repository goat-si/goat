import { createContext, useContext, useState, type ReactNode } from "react";
import { cn } from "~/lib/utils";
import { useWebT } from "../i18n/index.ts";
import { SlidersHorizontalIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { SidebarMenuButton } from "../components/ui/sidebar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { useClientSettings } from "../hooks/useSettings";
import { SidebarOrganizePanel } from "./deferredOrganizePanel.ts";
import { isSidebarOrganizeNonDefault, resolveSidebarGroupMode, useSidebarArchivedOnly, useSidebarExtraGroupMode } from "./sidebarOrganizeState.ts";

export type ExpandableSection = "group-by" | "sort-by" | null;

export interface SidebarOrganizePopoverProps {
  readonly activityActive?: boolean | undefined;
  readonly onToggleActivity?: (() => void) | undefined;
  readonly activityShortcutLabel?: string | null | undefined;
  readonly compact?: boolean | undefined;
  readonly onMarkAllRead?: (() => void) | undefined;
  readonly canMarkAllRead?: boolean | undefined;
}

// MUX-2: the trigger moves between the Priority (N) header and the view row when Group By changes the view, which
// remounts it. The list keeps the popover's open state and sections (SidebarOrganizeUiScope), so a choice made inside
// the popover never closes it; a popover outside a list keeps its own.
export interface OrganizeUi {
  readonly open: boolean;
  readonly openSection: ExpandableSection;
  readonly advancedOpen: boolean;
}
export type OrganizeUiPatch = Partial<OrganizeUi> | ((current: OrganizeUi) => Partial<OrganizeUi>);
const CLOSED_ORGANIZE_UI: OrganizeUi = { open: false, openSection: null, advancedOpen: false };
const SidebarOrganizeUiContext = createContext<readonly [OrganizeUi, (patch: OrganizeUiPatch) => void] | null>(null);

function useOrganizeUiState(): readonly [OrganizeUi, (patch: OrganizeUiPatch) => void] {
  const [ui, setUi] = useState<OrganizeUi>(CLOSED_ORGANIZE_UI);
  const patch = (next: OrganizeUiPatch) => setUi((current) => ({ ...current, ...(typeof next === "function" ? next(current) : next) }));
  return [ui, patch];
}

export function SidebarOrganizeUiScope({ children }: { readonly children: ReactNode }) {
  const value = useOrganizeUiState();
  return <SidebarOrganizeUiContext value={value}>{children}</SidebarOrganizeUiContext>;
}

type SidebarOrganizeActivity = Pick<SidebarOrganizePopoverProps, "activityActive" | "onToggleActivity" | "activityShortcutLabel">;

const SidebarOrganizeContext = createContext<SidebarOrganizeActivity>({});

export function SidebarOrganizeProvider({ children, ...value }: SidebarOrganizeActivity & { readonly children: ReactNode }) {
  return <SidebarOrganizeContext value={value}>{children}</SidebarOrganizeContext>;
}

/** A list view without a Priority (N) header (Projects, Status, None, Archived Only, or no priority threads): the same
 * 32px header row with the view's name and the organize trigger, so Sort/Filter is always one click away. */
export function SidebarOrganizeRow({ label }: { readonly label: string }) {
  return (
    <div data-sidebar-organize-row="" className="mx-1.5 flex h-8 shrink-0 items-center justify-between px-2">
      <span className="min-w-0 truncate text-xs font-medium text-sidebar-muted-foreground">{label}</span>
      <SidebarOrganizeFromContext compact />
    </div>
  );
}

export function SidebarOrganizeFromContext(props: Omit<SidebarOrganizePopoverProps, keyof SidebarOrganizeActivity>) {
  const activity = useContext(SidebarOrganizeContext);
  return <SidebarOrganizePopover {...activity} {...props} />;
}

export function SidebarOrganizePopover(props: SidebarOrganizePopoverProps) {
  const t = useWebT();
  const scoped = useContext(SidebarOrganizeUiContext);
  const own = useOrganizeUiState();
  const [{ open, openSection, advancedOpen }, patchUi] = scoped ?? own;
  const projectsSidebarEnabled = useClientSettings((s) => s.projectsSidebarEnabled);
  const projectSortOrder = useClientSettings((s) => s.sidebarProjectSortOrder);
  const threadSortOrder = useClientSettings((s) => s.sidebarThreadSortOrder);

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

  const triggerLabel = t("sidebar.organize.triggerAria");
  const triggerTooltip = props.activityShortcutLabel
    ? `${t("sidebar.organize.tooltip")} (${props.activityShortcutLabel})`
    : t("sidebar.organize.tooltip");

  return (
    <Popover
      open={open}
      onOpenChange={(nextOpen) => {
        patchUi(nextOpen ? { open: true } : CLOSED_ORGANIZE_UI);
      }}
    >
      <Tooltip>
        <TooltipTrigger
          render={
            <PopoverTrigger
              render={
                props.compact ? (
                  // The Priority (N) header sits outside the sidebar header's SidebarProvider: a plain micro button,
                  // the same as its clear-read neighbour.
                  <Button
                    variant="ghost-muted"
                    size="icon-micro"
                    type="button"
                    aria-label={triggerLabel}
                    data-sidebar-organize-trigger=""
                    data-sidebar-activity-toggle=""
                    {...(nonDefault ? { "data-organize-active": "" } : {})}
                    className={cn("relative shrink-0", open && "bg-sidebar-row-selected text-sidebar-foreground")}
                  />
                ) : (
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
                )
              }
            />
          }
        >
          <SlidersHorizontalIcon aria-hidden className={props.compact ? "size-3" : "size-4"} />
          {nonDefault ? (
            <span
              aria-hidden="true"
              data-sidebar-organize-indicator=""
              className="pointer-events-none absolute top-1 right-1 size-1.5 rounded-full bg-foreground ring-1 ring-sidebar"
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
        className="w-64 p-1.5 text-xs"
      >
        <SidebarOrganizePanel
          {...props} groupMode={groupMode} archivedOnly={archivedOnly} threadSortOrder={threadSortOrder} projectSortOrder={projectSortOrder}
          openSection={openSection} advancedOpen={advancedOpen} patchUi={patchUi}
        />
      </PopoverPopup>
    </Popover>
  );
}
