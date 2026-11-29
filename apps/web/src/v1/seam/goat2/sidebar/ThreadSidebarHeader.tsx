// GOAT 2 seam (lane F, owner new-thread brief part 2, 2026-11-29): the thread sidebar's top row from v1 - search, the
// project filter and new thread - as v1's Sidebar.tsx:2766-2800 renders it: SidebarThreadHeader (lifted) with
// SidebarProjectScope (lifted) over v1's project snapshots (sidebarProjectGrouping.ts buildSidebarProjectSnapshots, as
// hooks/useSidebarProjectGroups.ts:33-39 builds them). The search text, the highlighted result and the project scope
// live in one small store shared with the list (ThreadSidebarList), which lists v1's search results and applies the
// scope (v1 Sidebar.tsx:1125-1170, 1236-1258).
//
// GOAT 2 differences: projects come from the host's subscribe_projects (lane P5-P; until its module lands the host
// refuses and the list is empty, so v1 hides the filter as it does with no projects); new thread stays enabled without
// projects (GOAT 2 threads may start without one; v1 disables it at Sidebar.tsx:2782); thread search matches titles
// only until message search exists (P5-S), as v1 does before its server matches arrive. The project settings item has
// no settings page yet, so it opens nothing.
import type { EnvironmentProject } from "@goat/client-runtime/state/models";
import { DEFAULT_CLIENT_SETTINGS } from "@goat/contracts/settings";
import { OrchestrationProjectShell } from "@goat/contracts";
import * as Schema from "effect/Schema";
import { useRef, useSyncExternalStore, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { Project as WireProject } from "@goat2/contracts-rs";
import { SidebarProjectScope } from "../../../components/sidebar/SidebarProjectScope";
import { SidebarThreadHeader } from "../../../components/sidebar/SidebarThreadHeader";
import { SidebarProvider } from "../../../components/ui/sidebar";
import { buildSidebarProjectSnapshots, type SidebarProjectSnapshot } from "../../../sidebarProjectGrouping";
import { GOAT2_ENVIRONMENT_ID } from "../environment";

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
export const activeResultIndex = (s: SidebarSearchState) => Math.max(0, s.highlight === null ? 0 : s.results.indexOf(s.highlight));

const decodeProject = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationProjectShell));
const projectCache = new WeakMap<ReadonlyArray<WireProject>, ReadonlyArray<EnvironmentProject>>();
/** The host's projects as v1 EnvironmentProjects (the wire project is v1's project shell); archived and deleted left out. */
export function environmentProjectsOf(projects: ReadonlyArray<WireProject>): ReadonlyArray<EnvironmentProject> {
  const hit = projectCache.get(projects);
  if (hit) return hit;
  const out = projects.filter((p) => !p.archivedAt && !p.deletedAt).map((p) => ({ ...decodeProject(p), environmentId: GOAT2_ENVIRONMENT_ID }));
  projectCache.set(projects, out);
  return out;
}
const SETTINGS = {
  sidebarProjectGroupingMode: DEFAULT_CLIENT_SETTINGS.sidebarProjectGroupingMode,
  sidebarProjectGroupingOverrides: DEFAULT_CLIENT_SETTINGS.sidebarProjectGroupingOverrides,
};
const groupCache = new WeakMap<ReadonlyArray<EnvironmentProject>, SidebarProjectSnapshot[]>();
/** v1 useSidebarProjectGroups for GOAT 2's one environment (scratch projects grouped, as v1). */
export function sidebarProjectGroupsOf(projects: ReadonlyArray<EnvironmentProject>): SidebarProjectSnapshot[] {
  const hit = groupCache.get(projects);
  if (hit) return hit;
  const groups = buildSidebarProjectSnapshots({ projects, settings: SETTINGS, groupScratchProjects: true, primaryEnvironmentId: GOAT2_ENVIRONMENT_ID, resolveEnvironmentLabel: () => null });
  groupCache.set(projects, groups);
  return groups;
}
/** The physical project keys (environment:project) the chosen scope covers; null = every project (v1 isInSidebarProjectScope). */
export function scopedProjectKeysOf(groups: ReadonlyArray<SidebarProjectSnapshot>, scopeKeys: ReadonlyArray<string>): ReadonlySet<string> | null {
  if (scopeKeys.length === 0) return null;
  const chosen = groups.filter((g) => scopeKeys.includes(g.projectKey));
  if (chosen.length === 0) return null;
  return new Set(chosen.flatMap((g) => g.memberProjectRefs.map((ref) => `${ref.environmentId}:${ref.projectId}`)));
}

export function ThreadSidebarHeader(props: {
  readonly projects: ReadonlyArray<WireProject>;
  readonly onNewThread: () => void;
  readonly onOpenThread: (threadId: string) => void;
}) {
  const search = useThreadSidebarSearch();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const groups = sidebarProjectGroupsOf(environmentProjectsOf(props.projects));
  const scoped = groups.filter((g) => search.scopeKeys.includes(g.projectKey));
  const isSearching = search.query.trim().length > 0;
  const active = activeResultIndex(search);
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
  return (
    // v1 renders the header inside its SidebarProvider (its icon buttons are SidebarMenuButtons); GOAT 2's frame owns the
    // sidebar's open state, so this provider only answers those buttons, without the wrapper's full-height minimum.
    <SidebarProvider className="min-h-0">
    <SidebarThreadHeader
      hasProjects={groups.length > 0}
      projectScope={
        <SidebarProjectScope
          onAddProject={() => {}}
          projectGroups={groups}
          scopedProjectGroups={scoped}
          projectScopeKeys={search.scopeKeys}
          setProjectScopeKeys={(keys) => set({ scopeKeys: keys })}
          openProjectSettings={() => {}}
          showProjectEnvironments={false}
          primaryEnvironmentId={GOAT2_ENVIRONMENT_ID}
          environmentMachineById={new Map()}
        />
      }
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
    </SidebarProvider>
  );
}
