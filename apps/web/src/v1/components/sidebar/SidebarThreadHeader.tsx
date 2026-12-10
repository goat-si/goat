import { useWebT } from "~/seam/goat2/sidebar/webI18n";
/**
 * The sidebar header: one row holding search, project scope and new thread.
 *
 * Search owns the row's text and spans it. Project scope collapses to an icon
 * that sits with new-project and new-thread as a segmented group at the end.
 * The scope icon swaps to the project favicon while a project is selected,
 * so the header still names the scope after the row that showed it is gone.
 *
 * The scope picker itself is passed in: its combobox state lives with the rest
 * of the sidebar's scope logic.
 */
import { PlusIcon, SearchIcon, XIcon } from "~/components/solar";
import {
  type ComponentProps,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
  type RefObject,
} from "react";

import { cn } from "~/lib/utils";
import { Button } from "../ui/button";
import { SidebarInput, SidebarMenuButton } from "../ui/sidebar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";

export interface SidebarThreadHeaderProps {
  hasProjects: boolean;
  projectScope: ReactNode;
  activityToggle?: ReactNode;
  newChatLabel?: string;
  onNewThread: (event: ReactMouseEvent) => void;
  newThreadDisabled: boolean;
  newThreadShortcutLabel: string | null | undefined;
  newThreadInProjectShortcutLabel: string | null | undefined;
  /** Shift+click uses the current project instead of last work. */
  showNewThreadInProjectHint: boolean;
  searchInputRef: RefObject<HTMLInputElement | null>;
  searchQuery: string;
  onSearchQueryChange: (value: string) => void;
  onSearchKeyDown: (event: ReactKeyboardEvent<HTMLInputElement>) => void;
  isSearching: boolean;
  searchResultCount: number;
  activeSearchResultIndex: number;
  onClearSearch: () => void;
}

export function SidebarThreadHeader({
  hasProjects,
  projectScope,
  activityToggle,
  newChatLabel: providedNewChatLabel,
  onNewThread,
  newThreadDisabled,
  newThreadShortcutLabel,
  newThreadInProjectShortcutLabel,
  showNewThreadInProjectHint,
  searchInputRef,
  searchQuery,
  onSearchQueryChange,
  onSearchKeyDown,
  isSearching,
  searchResultCount,
  activeSearchResultIndex,
  onClearSearch,
}: SidebarThreadHeaderProps) {
  const t = useWebT();
  const newChatLabel = providedNewChatLabel ?? t("ux.sidebar.newChat");
  const resultsVisible = isSearching && searchResultCount > 0;
  // Shrinking results can remove the active option; never leave aria-activedescendant pointing at it.
  const activeResultExists = resultsVisible && activeSearchResultIndex < searchResultCount;
  const newThreadLabel = newThreadShortcutLabel
    ? `${newChatLabel} (${newThreadShortcutLabel})`
    : newChatLabel;

  return (
    <div className="@container/sidebar-header flex flex-col gap-[var(--chrome-control-gap)]">
      {/* Row 1: Search input + Folder project scope toggle */}
      <div className="shell-sidebar-action-row">
        <div className="shell-sidebar-search">
          <SearchIcon className="size-3.5 shrink-0 text-(--sidebar-icon-color)" />
          <SidebarInput
            ref={searchInputRef}
            nativeInput
            type="search"
            value={searchQuery}
            onChange={(event) => onSearchQueryChange(event.currentTarget.value)}
            onKeyDown={onSearchKeyDown}
            placeholder={t("split.search")}
            aria-label={t("split.search")}
            role="combobox"
            aria-autocomplete="list"
            aria-expanded={resultsVisible}
            aria-controls={resultsVisible ? "sidebar-thread-search-results" : undefined}
            aria-activedescendant={
              activeResultExists
                ? `sidebar-thread-search-result-${activeSearchResultIndex}`
                : undefined
            }
            className="min-w-0 flex-1 text-[13px]"
          />
          {isSearching ? (
            <Button
              type="button"
              size="icon-micro"
              variant="ghost-muted"
              className="shrink-0"
              aria-label={t("inbox.searchClear")}
              onClick={() => {
                onClearSearch();
                searchInputRef.current?.focus();
              }}
            >
              <XIcon className="size-3" />
            </Button>
          ) : null}
        </div>
        {hasProjects ? (
          <div className="flex shrink-0 items-center">{projectScope}</div>
        ) : null}
      </div>

      {/* Row 2: + New chat (⌘N auto-hides <= 205px) + Activity View toggle aligned 1:1 under Folder */}
      <div className="shell-sidebar-action-row">
        <Tooltip>
          <TooltipTrigger
            render={
              <button
                type="button"
                data-sidebar-new-chat=""
                aria-label={newChatLabel}
                disabled={newThreadDisabled}
                onClick={onNewThread}
                className="shell-sidebar-action"
              />
            }
          >
            <PlusIcon aria-hidden className="size-3.5 shrink-0 text-sidebar-foreground" />
            <span className="min-w-0 flex-1 truncate">{newChatLabel}</span>
            {newThreadShortcutLabel ? (
              <kbd className="shell-sidebar-shortcut hidden @[205px]/sidebar-header:inline">
                {newThreadShortcutLabel}
              </kbd>
            ) : null}
          </TooltipTrigger>
          <TooltipPopup side="bottom">
            {showNewThreadInProjectHint ? (
              <span className="flex flex-col gap-0.5">
                <span>{newThreadLabel}</span>
                <span className="text-muted-foreground">
                  New thread in current project: Shift+click
                  {newThreadInProjectShortcutLabel ? ` (${newThreadInProjectShortcutLabel})` : ""}
                </span>
              </span>
            ) : (
              newThreadLabel
            )}
          </TooltipPopup>
        </Tooltip>
        {activityToggle ? (
          <div className="flex shrink-0 items-center">{activityToggle}</div>
        ) : null}
      </div>
    </div>
  );
}

export function SidebarHeaderIconButton({
  label,
  tooltip = label,
  className,
  children,
  ...rest
}: {
  label: string;
  tooltip?: ReactNode;
  className?: string | undefined;
  children?: ReactNode;
} & Omit<
  ComponentProps<typeof SidebarMenuButton>,
  "children" | "className" | "tooltip" | "isActive" | "aria-label"
>) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <SidebarMenuButton
            size="icon"
            type="button"
            aria-label={label}
            {...rest}
            className={cn("relative size-7 shrink-0", className)}
          />
        }
      >
        {children}
        <span
          aria-hidden
          className="pointer-events-none absolute left-1/2 top-1/2 size-[max(100%,3rem)] -translate-1/2 pointer-fine:hidden"
        />
      </TooltipTrigger>
      <TooltipPopup side="top">{tooltip}</TooltipPopup>
    </Tooltip>
  );
}
