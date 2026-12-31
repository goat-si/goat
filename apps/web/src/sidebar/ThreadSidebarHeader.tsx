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
// Sidebar.tsx:2782). Thread search matches titles and live host messages via useThreadSearch (v1 Sidebar.tsx:1095-1140,
// SidebarSearchResultRow). Project settings opens `/settings/projects` through the GOAT 2 v1 navigator with the chosen
// project pre-selected. The scope persists in localStorage across reloads.
import { useRef, useSyncExternalStore, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import type { Project as WireProject } from "@goat2/contracts-rs";
import {
  EnvironmentId,
  ThreadId,
  type KeybindingShortcut,
  type ResolvedKeybindingsConfig,
} from "@goat2/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { useOptionalHostClient } from "../host/HostProvider";
import { threadKeyParts } from "../host/threadIdentity.ts";
import { sidebarNavigation } from "../ui-state/sidebarJump.ts";
import { openThreadFindOnQuery, type PendingThreadFind } from "../components/chat/threadFindStore";
import { FolderIcon } from "../components/solar";
import { SidebarProjectScope } from "../components/sidebar/SidebarProjectScope";
import { SidebarThreadHeader } from "../components/sidebar/SidebarThreadHeader";
import type { SidebarRouteReveal } from "../components/sidebar/routeReveal";
import { SidebarProvider } from "../components/ui/sidebar";
import { SidebarMenuButton } from "../components/ui/sidebar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { effectiveShortcutsForCommand, formatShortcutLabel } from "../keybindings";
import { selectProjectGroupingSettings } from "@goat2/client/runtime/state/projectGrouping";
import { useClientSettings } from "../hooks/useSettings";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { useResolvedKeybindings } from "../keybindingsStore";
import { openCommandPalette } from "../commandPaletteBus";
import { OpenCommandPaletteDialog } from "../components/CommandPalette";
import { usePerceivedPerfPrewarmList } from "../hooks/usePerceivedPerfPrewarm";
import { runPerceivedPerfPrewarm } from "../lib/perceivedPerfPrewarm";

import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import type { SidebarSearchResultsProps } from "./SidebarSearchResults.tsx";

// Keep the search-only list out of the initial thread view. Start fetching on focus,
// before typing. A failed preload is retried by the mounted results with an inline retry.
export const DeferredSidebarSearchResults = deferredSurface<SidebarSearchResultsProps>(
  () => import("./SidebarSearchResults.tsx").then((m) => m.SidebarSearchResults),
  { failed: DeferredLoadFailedNotice },
);

function prewarmThreadSidebarPalette(key: string): void {
  void runPerceivedPerfPrewarm("composer-palette", key, OpenCommandPaletteDialog.preload).catch(() => undefined);
}
import { useNavigate } from "../npm-shims/tanstack-react-router";
import type { Goat2SidebarCard } from "./cardShell";
import { environmentProjectsOf, sidebarProjectGroupsOf } from "./sidebarProjects";
import { useWebT } from "../i18n/index.ts";

const EMPTY_HOST_CARDS: Readonly<Record<string, Goat2SidebarCard>> = {};
const READ_EMPTY_HOST_CARDS = () => EMPTY_HOST_CARDS;

interface SidebarSearchState {
  readonly query: string;
  /** The highlighted result's thread id; null starts at the top (v1 searchHighlightKey). */
  readonly highlight: string | null;
  /** The list's current results, in order (thread ids). */
  readonly results: ReadonlyArray<string>;
  /** v1 projectScopeKeys: the chosen project groups' keys; empty = all projects. */
  readonly scopeKeys: ReadonlyArray<string>;
}

export const SIDEBAR_PROJECT_SCOPE_STORAGE_KEY = "goat2:sidebar:project-scope";

function normalizeScopeKeys(keys: ReadonlyArray<string>): ReadonlyArray<string> {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const key of keys) {
    if (typeof key !== "string" || key.trim().length === 0 || seen.has(key)) continue;
    seen.add(key);
    out.push(key);
  }
  return out;
}

function sameScopeKeys(a: ReadonlyArray<string>, b: ReadonlyArray<string>): boolean {
  return a.length === b.length && a.every((key, index) => key === b[index]);
}

export function readPersistedSidebarScopeKeys(): ReadonlyArray<string> {
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") return [];
    const raw = window.localStorage.getItem(SIDEBAR_PROJECT_SCOPE_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return normalizeScopeKeys(parsed.filter((item): item is string => typeof item === "string"));
  } catch {
    return [];
  }
}

export function writePersistedSidebarScopeKeys(keys: ReadonlyArray<string>): void {
  const normalized = normalizeScopeKeys(keys);
  try {
    if (typeof window === "undefined" || typeof window.localStorage === "undefined") return;
    if (normalized.length === 0) {
      window.localStorage.removeItem(SIDEBAR_PROJECT_SCOPE_STORAGE_KEY);
    } else {
      window.localStorage.setItem(SIDEBAR_PROJECT_SCOPE_STORAGE_KEY, JSON.stringify(normalized));
    }
  } catch {
    // Storage unavailable (private mode, quota exceeded, or SSR).
  }
}

let state: SidebarSearchState = {
  query: "",
  highlight: null,
  results: [],
  scopeKeys: readPersistedSidebarScopeKeys(),
};
let resultFinds: ReadonlyMap<string, PendingThreadFind> = new Map();
const listeners = new Set<() => void>();
let listeningToStorage = false;
function handleScopeStorageEvent(event: StorageEvent) {
  if (event.key !== null && event.key !== SIDEBAR_PROJECT_SCOPE_STORAGE_KEY) return;
  hydrateThreadSidebarScopeFromStorage();
}
function set(patch: Partial<SidebarSearchState>) {
  const next = { ...state, ...patch };
  if (Object.keys(patch).every((k) => next[k as keyof SidebarSearchState] === state[k as keyof SidebarSearchState])) return;
  state = next;
  for (const l of listeners) l();
}
const subscribe = (l: () => void) => {
  listeners.add(l);
  if (!listeningToStorage && typeof window !== "undefined" && typeof window.addEventListener === "function") {
    window.addEventListener("storage", handleScopeStorageEvent);
    listeningToStorage = true;
  }
  return () => {
    listeners.delete(l);
    if (listeners.size === 0 && listeningToStorage && typeof window !== "undefined" && typeof window.removeEventListener === "function") {
      window.removeEventListener("storage", handleScopeStorageEvent);
      listeningToStorage = false;
    }
  };
};
export function useThreadSidebarSearch(): SidebarSearchState {
  return useSyncExternalStore(subscribe, () => state, () => state);
}
/** The list publishes its results (and any message-match pending find targets) so the header's arrows and Enter walk them. */
export function publishThreadSidebarResults(
  results: ReadonlyArray<string>,
  finds?: ReadonlyMap<string, PendingThreadFind>,
) {
  resultFinds = finds ?? new Map();
  if (results.length === state.results.length && results.every((id, i) => id === state.results[i])) return;
  set({ results });
}
/** A list that closes takes its own results back, never the ones another list published since. */
export function withdrawThreadSidebarResults(results: ReadonlyArray<string>) {
  if (results.length === state.results.length && results.every((id, i) => id === state.results[i])) publishThreadSidebarResults([]);
}
export function setThreadSidebarHighlight(threadId: string | null) { set({ highlight: threadId }); }
export function clearThreadSidebarSearch() {
  resultFinds = new Map();
  set({ query: "", highlight: null, results: [] });
}
/** Opens a sidebar search result (click or Enter), launching ThreadFind on the matched message when listed via message match (v1 Sidebar.tsx:1223-1233). */
export function openSidebarSearchResult(
  threadId: string,
  onOpenThread: (threadId: string) => void,
  pendingFind?: PendingThreadFind | null,
): void {
  const find = pendingFind === undefined ? resultFinds.get(threadId) : pendingFind;
  clearThreadSidebarSearch();
  onOpenThread(threadId);
  if (find) {
    const remote = threadKeyParts(threadId);
    openThreadFindOnQuery(
      scopedThreadKey(
        remote
          ? scopeThreadRef(EnvironmentId.make(remote.nodeId), ThreadId.make(remote.threadId))
          : scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)),
      ),
      find,
    );
  }
}
/** Updates the active sidebar project scope in memory and persists it to localStorage. */
export function setThreadSidebarScopeKeys(keys: ReadonlyArray<string>): void {
  const normalized = normalizeScopeKeys(keys);
  writePersistedSidebarScopeKeys(normalized);
  if (sameScopeKeys(state.scopeKeys, normalized)) return;
  set({ scopeKeys: normalized });
}
/** Re-reads the persisted sidebar project scope from localStorage into the store. */
export function hydrateThreadSidebarScopeFromStorage(): ReadonlyArray<string> {
  const persisted = readPersistedSidebarScopeKeys();
  if (!sameScopeKeys(state.scopeKeys, persisted)) {
    set({ scopeKeys: persisted });
  }
  return persisted;
}
/** v1 writes a widened scope back (Sidebar.tsx:944-955). */
export function clearThreadSidebarScope() { setThreadSidebarScopeKeys([]); }
export const activeResultIndex = (s: SidebarSearchState) => Math.max(0, s.highlight === null ? 0 : s.results.indexOf(s.highlight));
function isModNShortcut(shortcut: KeybindingShortcut): boolean {
  return (
    shortcut.key === "n" &&
    shortcut.modKey &&
    !shortcut.metaKey &&
    !shortcut.ctrlKey &&
    !shortcut.altKey &&
    !shortcut.shiftKey
  );
}

function isLegacyNewChatAlias(shortcut: KeybindingShortcut): boolean {
  return (
    shortcut.key === "o" &&
    shortcut.modKey &&
    shortcut.shiftKey &&
    !shortcut.metaKey &&
    !shortcut.ctrlKey &&
    !shortcut.altKey
  );
}

/**
 * Resolves the displayed shortcut badge for `+ New chat` (`chat.new`).
 *
 * `DEFAULT_KEYBINDINGS` binds both `mod+n` and legacy alias `mod+shift+o` to `chat.new`.
 * Because `effectiveShortcutsForCommand` walks backwards, `mod+shift+o` (`⇧⌘O`) lands
 * first by default. When `mod+shift+o` is first while `mod+n` is still actively bound to
 * `chat.new`, prefer `mod+n` (`⌘N` / `Ctrl+N`) while still honoring custom overrides.
 */
export function resolveNewChatShortcutLabel(
  keybindings: ResolvedKeybindingsConfig,
  platform = typeof navigator !== "undefined" ? navigator.platform : "",
): string | null {
  const effective = effectiveShortcutsForCommand(keybindings, "chat.new", { platform });
  const primary = effective[0];
  if (!primary) return null;
  if (isLegacyNewChatAlias(primary)) {
    const modN = effective.find(isModNShortcut);
    if (modN) return formatShortcutLabel(modN, platform);
  }
  return formatShortcutLabel(primary, platform);
}

/** v1 SidebarRouteReveal: only a route change may widen the chosen scope to list the open thread. */
export const threadSidebarRouteReveal: SidebarRouteReveal = { observedKey: null, pendingKey: null };

export function ThreadSidebarHeader(props: {
  readonly projects: ReadonlyArray<WireProject>;
  /** The host's refusal of subscribe_projects while its projects module is a lane; null once projects are served. */
  readonly projectsUnavailable?: string | null;
  readonly onNewThread: () => void;
  readonly onOpenThread: (threadId: string) => void;
  /** Row 2's slot beside + New chat: the [>_] quick terminal (MUX-2). Sort/Filter moved to the Priority header. */
  readonly quickTerminal?: ReactNode;
}) {
  const th = useWebT();
  const search = useThreadSidebarSearch();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const navigate = useNavigate();
  const projectGroupingSettings = useClientSettings(selectProjectGroupingSettings);
  const projectSortOrder = useClientSettings((s) => s.sidebarProjectSortOrder);
  const keybindings = useResolvedKeybindings();
  const hostClient = useOptionalHostClient();
  const palettePrewarm = usePerceivedPerfPrewarmList("composer-palette", prewarmThreadSidebarPalette);
  // The picker owns the activity-order subscription, so a closed single/no-scope header stays quiet.
  const lastGroups = useRef<ReturnType<typeof sidebarProjectGroupsOf> | null>(null);
  const readGroups = () => {
    const next = sidebarProjectGroupsOf(environmentProjectsOf(props.projects), {
      grouping: projectGroupingSettings,
      sortOrder: projectSortOrder,
      cards: hostClient ? hostClient.getSnapshot().state.cards : READ_EMPTY_HOST_CARDS(),
    });
    const prev = lastGroups.current;
    if (prev && prev.length === next.length && prev.every((group, i) => group === next[i])) return prev;
    lastGroups.current = next;
    return next;
  };
  const groups = sidebarProjectGroupsOf(environmentProjectsOf(props.projects), {
    grouping: projectGroupingSettings,
    sortOrder: projectSortOrder,
  });
  const scoped = groups.filter((g) => search.scopeKeys.includes(g.projectKey));
  const newThreadShortcutLabel = resolveNewChatShortcutLabel(keybindings);
  const isSearching = search.query.trim().length > 0;
  const active = activeResultIndex(search);
  const unavailable = props.projectsUnavailable ?? null;
  const clear = () => clearThreadSidebarSearch();
  const openResult = (index: number) => {
    const threadId = state.results[index];
    if (!threadId) return false;
    openSidebarSearchResult(threadId, props.onOpenThread);
    return true;
  };
  // v1 handleThreadSearchKeyDown (Sidebar.tsx:1234-1258). Reads the live module store so rapid
  // ArrowDown+Enter keystrokes in the same frame always target the latest highlight/results.
  const onKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    const current = state;
    if (current.query.trim().length === 0) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      clear();
      return;
    }
    const count = current.results.length;
    if (count === 0) return;
    const currentActive = activeResultIndex(current);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      set({ highlight: current.results[(currentActive + step + count) % count] ?? null });
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      openResult(currentActive);
    }
  };
  const projectScope = unavailable !== null ? (
    // v1's header icon button (SidebarHeaderIconButton's markup) in its disabled state, saying why (owner brief: v1's
    // disabled state with the reason). A disabled SidebarMenuButton takes no pointer or focus, so the tooltip hangs on a
    // focusable wrapper around it.
    <Tooltip>
      <TooltipTrigger render={<span tabIndex={0} role="button" aria-disabled="true" data-projects-unavailable="" aria-label={th("sidebar.header.projectsUnavailableAria", { reason: unavailable })} className="inline-flex rounded-md focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring/70" />}>
        <SidebarMenuButton size="icon" type="button" disabled aria-hidden tabIndex={-1} className="relative size-7 shrink-0">
          <FolderIcon className="size-4" />
        </SidebarMenuButton>
      </TooltipTrigger>
      <TooltipPopup side="top">{th("sidebar.header.projectsUnavailable", { reason: unavailable })}</TooltipPopup>
    </Tooltip>
  ) : (
    <SidebarProjectScope
      // v1 Sidebar.tsx:879-882: Add project opens the command palette's add-project mode; GOAT 2's thread mode answers
      // that request (seam goat2/addProject.ts, gap G4).
      onAddProject={() => openCommandPalette({ open: "add-project" })}
      projectGroups={groups}
      scopedProjectGroups={scoped}
      {...(hostClient ? { projectOrderSource: { subscribe: hostClient.subscribe, getSnapshot: readGroups } } : {})}
      projectScopeKeys={search.scopeKeys}
      setProjectScopeKeys={setThreadSidebarScopeKeys}
      openProjectSettings={(project) => {
        void navigate({ to: "/settings/projects", search: { projectId: project.id } });
      }}
      showProjectEnvironments={false}
      primaryEnvironmentId={GOAT2_ENVIRONMENT_ID}
      environmentMachineById={new Map()}
    />
  );
  return (
    // v1 renders the header inside its SidebarProvider (its icon buttons are SidebarMenuButtons); GOAT 2's frame owns the
    // sidebar's open state, so this provider only answers those buttons. Stacked and full width as in v1's SidebarGroup.
    <SidebarProvider className="min-h-0 flex-col" ref={node => {
      if (!node) return;
      const doc = node.ownerDocument;
      sidebarNavigation.set(doc, { search: isSearching ? openResult : null, open: props.onOpenThread });
      return () => { sidebarNavigation.delete(doc); };
    }}>
      <div {...palettePrewarm.containerProps} {...palettePrewarm.propsFor("thread-sidebar-palette")}
        onFocusCapture={(event) => {
          if (event.target === inputRef.current) void DeferredSidebarSearchResults.preload().catch(() => undefined);
        }}>
        <SidebarThreadHeader
        hasProjects={unavailable !== null || groups.length > 0}
        projectScope={projectScope}
        rowAction={props.quickTerminal}
        onNewThread={() => props.onNewThread()}
        newThreadDisabled={false}
        newThreadShortcutLabel={newThreadShortcutLabel}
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
      </div>
    </SidebarProvider>
  );
}
