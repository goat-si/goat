import { useWebT } from "~/sidebar/webI18n";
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
import { ArrowUpFromLineIcon, PlusIcon, SearchIcon, XIcon } from "~/components/solar";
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
  /** Row 2's 32x32 slot beside + New chat (GOAT 2 MUX-2: the [>_] quick terminal keycap). */
  rowAction?: ReactNode;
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
  rowAction,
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
    <div className="@container/sidebar-header relative flex flex-col gap-1.5">
      <div
        data-thread-unparent-dock=""
        className="absolute inset-x-0 inset-y-1 z-10 hidden items-center justify-center gap-2 rounded-lg border border-(--border-strong) bg-(--surface-bevel-inner) px-2 text-center text-xs font-medium text-(--fg-primary) data-[thread-unparent-dropzone]:flex"
      >
        <ArrowUpFromLineIcon aria-hidden className="size-4 shrink-0" />
        <span className="text-balance">{t("sidebar.move.dropTop")}</span>
      </div>
      {/* Row 1: Search input + Folder project scope toggle */}
      <div className="flex items-center gap-1">
        <div className="flex h-8 min-w-0 flex-1 items-center gap-2 rounded-md px-2 py-1.5 text-[13px] font-medium text-sidebar-muted-foreground hover:bg-sidebar-row-hover hover:text-sidebar-foreground redesign:focus-within:bg-sidebar-row-hover redesign:focus-within:text-sidebar-foreground redesign:focus-within:ring-1 redesign:focus-within:ring-inset redesign:focus-within:ring-ring/70">
          <SearchIcon className="size-3.5 shrink-0 text-(--sidebar-icon-color)" />
          <SidebarInput
            ref={searchInputRef}
            nativeInput
            type="search"
            value={searchQuery}
            onChange={(event) => onSearchQueryChange(event.currentTarget.value)}
            onKeyDown={onSearchKeyDown}
            placeholder="Search"
            aria-label="Search threads"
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
              aria-label="Clear thread search"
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

      {/* Row 2: + New chat tactile keycap CTA (⌘N auto-hides <= 205px) + the [>_] quick terminal keycap */}
      <div className="flex items-center gap-1">
        <Tooltip>
          <TooltipTrigger
            render={
              <button
                type="button"
                data-sidebar-new-chat=""
                aria-label={newChatLabel}
                disabled={newThreadDisabled}
                onClick={onNewThread}
                className={cn(
                  "flex h-8 min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-lg px-2.5 text-left text-[13px] font-medium text-sidebar-foreground outline-none",
                  "bg-(--surface-bevel-inner) border border-(--border-bevel-inner)",
                  "shadow-[inset_0_1px_0_var(--bevel-highlight),0_1px_2px_var(--bevel-contact-shadow)]",
                  "hover:bg-sidebar-row-hover active:scale-[0.985]",
                  "focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
                  "disabled:pointer-events-none disabled:opacity-50",
                )}
              />
            }
          >
            <PlusIcon aria-hidden className="size-3.5 shrink-0 text-sidebar-foreground" />
            <span className="min-w-0 flex-1 truncate">{newChatLabel}</span>
            {newThreadShortcutLabel ? (
              <kbd className="hidden shrink-0 font-sans text-[11px] font-normal text-sidebar-muted-foreground @[205px]/sidebar-header:inline">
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
        {rowAction ? (
          <div className="flex shrink-0 items-center">{rowAction}</div>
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
