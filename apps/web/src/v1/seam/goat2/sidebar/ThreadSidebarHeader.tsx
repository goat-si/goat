// GOAT 2 seam (lane F, owner new-thread brief part 2, 2026-11-29): the thread sidebar's top row from v1 - search, the
// project filter and new thread - as v1's Sidebar.tsx:2766-2800 renders it: SidebarThreadHeader (lifted) with
// SidebarProjectScope (lifted) over v1's project snapshots of the host's projects (sidebarProjects.ts). The search text,
// the highlighted result and the project scope live in one small store shared with the list (ThreadSidebarList), which
// lists v1's search results and applies the scope (v1 Sidebar.tsx:1125-1170, 1236-1258); the route reveal record that
// lets a route change widen the scope (v1 routeReveal.ts, owned by AppSidebarLayout in v1) lives here too, so it outlives
// a remount as v1's does.
//
// GOAT 2 differences: projects come from the host's subscribe_projects (lane P5-P). While the host refuses it, the
// filter shows v1's header icon button disabled, its reason on hover; with the feed served but empty,
// v1 hides it. New thread stays enabled without projects (GOAT 2 threads may start without one; v1 disables it at
// Sidebar.tsx:2782). Thread search matches titles only until message search exists (P5-S). The app has no client
// command to add a project or open its settings yet (the project operations are agent tools), so those two items answer
// with a one-line notice under the row. The scope lives for the app session (v1 persists it).
import { useEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { Project as WireProject } from "@goat2/contracts-rs";
import { FolderIcon } from "../../../components/solar";
import { SidebarProjectScope } from "../../../components/sidebar/SidebarProjectScope";
import { SidebarThreadHeader } from "../../../components/sidebar/SidebarThreadHeader";
import type { SidebarRouteReveal } from "../../../components/sidebar/routeReveal";
import { SidebarProvider } from "../../../components/ui/sidebar";
import { SidebarMenuButton } from "../../../components/ui/sidebar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { openCommandPalette } from "../../../commandPaletteBus";
import { environmentProjectsOf, sidebarProjectGroupsOf } from "./sidebarProjects";

interface SidebarSearchState {
  readonly query: string;
  /** The highlighted result's thread id; null starts at the top (v1 searchHighlightKey). */
  readonly highlight: string | null;
  /** The list's current results, in order (thread ids). */
  readonly results: ReadonlyArray<string>;
  /** v1 projectScopeKeys: the chosen project groups' keys; empty = all projects. */
  readonly scopeKeys: ReadonlyArray<string>;
}

let state: SidebarSearchState = { query: "", highlight: null, results: [], scopeKeys: [] };
const listeners = new Set<() => void>();
function set(patch: Partial<SidebarSearchState>) {
  const next = { ...state, ...patch };
  if (Object.keys(patch).every((k) => next[k as keyof SidebarSearchState] === state[k as keyof SidebarSearchState])) return;
  state = next;
  for (const l of listeners) l();
}
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l); }; };
export function useThreadSidebarSearch(): SidebarSearchState {
  return useSyncExternalStore(subscribe, () => state, () => state);
}
/** The list publishes its results so the header's arrows and Enter walk them. */
export function publishThreadSidebarResults(results: ReadonlyArray<string>) {
  if (results.length === state.results.length && results.every((id, i) => id === state.results[i])) return;
  set({ results });
}
export function setThreadSidebarHighlight(threadId: string | null) { set({ highlight: threadId }); }
export function clearThreadSidebarSearch() { set({ query: "", highlight: null }); }
/** v1 writes a widened scope back (Sidebar.tsx:944-955). */
export function clearThreadSidebarScope() { set({ scopeKeys: [] }); }
export const activeResultIndex = (s: SidebarSearchState) => Math.max(0, s.highlight === null ? 0 : s.results.indexOf(s.highlight));
/** v1 SidebarRouteReveal: only a route change may widen the chosen scope to list the open thread. */
export const threadSidebarRouteReveal: SidebarRouteReveal = { observedKey: null, pendingKey: null };

export function ThreadSidebarHeader(props: {
  readonly projects: ReadonlyArray<WireProject>;
  /** The host's refusal of subscribe_projects while its projects module is a lane; null once projects are served. */
  readonly projectsUnavailable?: string | null;
  readonly onNewThread: () => void;
  readonly onOpenThread: (threadId: string) => void;
}) {
  const search = useThreadSidebarSearch();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  useEffect(() => {
    if (notice === null) return;
    const timer = setTimeout(() => setNotice(null), 6000);
    return () => clearTimeout(timer);
  }, [notice]);
  const groups = sidebarProjectGroupsOf(environmentProjectsOf(props.projects));
  const scoped = groups.filter((g) => search.scopeKeys.includes(g.projectKey));
  const isSearching = search.query.trim().length > 0;
  const active = activeResultIndex(search);
  const unavailable = props.projectsUnavailable ?? null;
  const clear = () => set({ query: "", highlight: null });
  // v1 handleThreadSearchKeyDown (Sidebar.tsx:1234-1258).
  const onKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.key === "Escape" && isSearching) {
      event.preventDefault();
      event.stopPropagation();
      clear();
      return;
    }
    const count = search.results.length;
    if (count === 0) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      set({ highlight: search.results[(active + step + count) % count] ?? null });
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      const threadId = search.results[active];
      if (threadId) { clear(); props.onOpenThread(threadId); }
    }
  };
  const projectScope = unavailable !== null ? (
    // v1's header icon button (SidebarHeaderIconButton's markup) in its disabled state, saying why (owner brief: v1's
    // disabled state with the reason). A disabled SidebarMenuButton takes no pointer or focus, so the tooltip hangs on a
    // focusable wrapper around it.
    <Tooltip>
      <TooltipTrigger render={<span tabIndex={0} role="button" aria-disabled="true" data-projects-unavailable="" aria-label={`Filter threads by project (unavailable: ${unavailable})`} className="inline-flex rounded-md focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring/70" />}>
        <SidebarMenuButton size="icon" type="button" disabled aria-hidden tabIndex={-1} className="relative size-7 shrink-0">
          <FolderIcon className="size-4" />
        </SidebarMenuButton>
      </TooltipTrigger>
      <TooltipPopup side="top">{`Projects are not available yet: ${unavailable}`}</TooltipPopup>
    </Tooltip>
  ) : (
    <SidebarProjectScope
      // v1 Sidebar.tsx:879-882: Add project opens the command palette's add-project mode; GOAT 2's thread mode answers
      // that request (seam goat2/addProject.ts, gap G4).
      onAddProject={() => openCommandPalette({ open: "add-project" })}
      projectGroups={groups}
      scopedProjectGroups={scoped}
      projectScopeKeys={search.scopeKeys}
      setProjectScopeKeys={(keys) => set({ scopeKeys: keys })}
      openProjectSettings={(project) => setNotice(`Project settings for ${project.displayName} are not available yet.`)}
      showProjectEnvironments={false}
      primaryEnvironmentId={GOAT2_ENVIRONMENT_ID}
      environmentMachineById={new Map()}
    />
  );
  return (
    // v1 renders the header inside its SidebarProvider (its icon buttons are SidebarMenuButtons); GOAT 2's frame owns the
    // sidebar's open state, so this provider only answers those buttons. Stacked and full width as in v1's SidebarGroup.
    <SidebarProvider className="min-h-0 flex-col">
      <SidebarThreadHeader
        hasProjects={unavailable !== null || groups.length > 0}
        projectScope={projectScope}
        onNewThread={() => props.onNewThread()}
        newThreadDisabled={false}
        newThreadShortcutLabel={null}
        newThreadInProjectShortcutLabel={null}
        showNewThreadInProjectHint={false}
        searchInputRef={inputRef}
        searchQuery={search.query}
        onSearchQueryChange={(value) => set({ query: value, highlight: null })}
        onSearchKeyDown={onKeyDown}
        isSearching={isSearching}
        searchResultCount={search.results.length}
        activeSearchResultIndex={active}
        onClearSearch={clear}
      />
      {notice !== null ? <p role="status" data-sidebar-header-notice="" className="px-2 pt-1 text-xs text-sidebar-muted-foreground">{notice}</p> : null}
    </SidebarProvider>
  );
}
