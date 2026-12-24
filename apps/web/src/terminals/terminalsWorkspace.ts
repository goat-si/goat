// The Terminals workspace's layout (lane T2): tabs, each a split tree of terminal panes built on @goat2/client's pure
// multiplexer layout (splitPane, closePane, toggleMaximizePane). A pane holds one terminal of a thread (terminals are
// thread-scoped on the host) or a launcher. The model only arranges terminals: opening, splitting and closing PTYs is
// the caller's job (TerminalsMode.tsx). Pure.
import {
  adjacentPaneId,
  closePane,
  createMuxLayout,
  equalizeSplitPanes,
  focusPane,
  movePane,
  parseMuxLayout,
  setPaneContent,
  splitPane,
  toggleMaximizePane,
  updateSplitWeights,
  type MuxLayoutState,
  type MuxNode,
  type MuxPaneContent,
  type MuxPaneDirection,
  type MuxPaneNode,
  type TerminalPaneContent,
} from "@goat2/client";
import { isRecord } from "~/lib/records.ts";

/** One terminal: its owner thread (host key), the PTY id, its machine ("local" for this one) and its start folder. */
export interface TerminalRef {
  readonly threadKey: string;
  readonly terminalId: string;
  readonly machineId: string;
  readonly cwd: string;
}

export interface TerminalsTab {
  readonly id: string;
  /** The person's name for the tab; null shows the focused terminal's title. */
  readonly title: string | null;
  readonly layout: MuxLayoutState;
}

export interface TerminalsWorkspaceState {
  readonly tabs: readonly TerminalsTab[];
  readonly activeTabId: string | null;
  readonly nextTabId: number;
  /** Threads this workspace opened terminals in: their terminal lists stay watched so the sidebar keeps them. */
  readonly owners: readonly string[];
}

export const TERMINALS_MAX_PANES = 6;
export const TERMINALS_MAX_TABS = 12;

export const EMPTY_TERMINALS_WORKSPACE: TerminalsWorkspaceState = { tabs: [], activeTabId: null, nextTabId: 1, owners: [] };

const LAUNCHER: MuxPaneContent = { kind: "launcher" };

export function terminalContent(ref: TerminalRef): TerminalPaneContent {
  return { kind: "terminal", binding: { mode: "pinned", machineId: ref.machineId, cwd: ref.cwd || "~", threadKey: ref.threadKey }, activeTerminalId: ref.terminalId, terminalIds: [ref.terminalId] };
}

export function refOfContent(content: MuxPaneContent): TerminalRef | null {
  if (content.kind !== "terminal" || content.binding.mode !== "pinned" || !content.binding.threadKey || content.activeTerminalId === null) return null;
  return { threadKey: content.binding.threadKey, terminalId: content.activeTerminalId, machineId: content.binding.machineId, cwd: content.binding.cwd };
}

export const sameTerminal = (a: Pick<TerminalRef, "threadKey" | "terminalId">, b: Pick<TerminalRef, "threadKey" | "terminalId">) =>
  a.threadKey === b.threadKey && a.terminalId === b.terminalId;

export function panesOf(node: MuxNode): MuxPaneNode[] {
  return node.type === "pane" ? [node] : [...panesOf(node.children[0]), ...panesOf(node.children[1])];
}

export function paneOf(layout: MuxLayoutState, paneId: string): MuxPaneNode | null {
  return panesOf(layout.root).find((pane) => pane.id === paneId) ?? null;
}

export function activeTab(state: TerminalsWorkspaceState): TerminalsTab | null {
  return state.tabs.find((tab) => tab.id === state.activeTabId) ?? null;
}

/** Every terminal a pane shows, with where it is. */
export function shownTerminals(state: TerminalsWorkspaceState): Array<{ readonly tabId: string; readonly paneId: string; readonly ref: TerminalRef }> {
  return state.tabs.flatMap((tab) => panesOf(tab.layout.root).flatMap((pane) => {
    const ref = refOfContent(pane.content);
    return ref ? [{ tabId: tab.id, paneId: pane.id, ref }] : [];
  }));
}

export function locateTerminal(state: TerminalsWorkspaceState, ref: Pick<TerminalRef, "threadKey" | "terminalId">): { readonly tabId: string; readonly paneId: string } | null {
  const found = shownTerminals(state).find((entry) => sameTerminal(entry.ref, ref));
  return found ? { tabId: found.tabId, paneId: found.paneId } : null;
}

function withOwner(owners: readonly string[], threadKey: string): readonly string[] {
  return owners.includes(threadKey) ? owners : [...owners, threadKey];
}

function updateTab(state: TerminalsWorkspaceState, tabId: string, fn: (tab: TerminalsTab) => TerminalsTab): TerminalsWorkspaceState {
  let changed = false;
  const tabs = state.tabs.map((tab) => {
    if (tab.id !== tabId) return tab;
    const next = fn(tab);
    if (next !== tab) changed = true;
    return next;
  });
  return changed ? { ...state, tabs } : state;
}

function addTab(state: TerminalsWorkspaceState, content: MuxPaneContent): TerminalsWorkspaceState {
  const id = "tab-" + state.nextTabId;
  const tab: TerminalsTab = { id, title: null, layout: createMuxLayout(content) };
  return { ...state, tabs: [...state.tabs, tab], activeTabId: id, nextTabId: state.nextTabId + 1 };
}

/** A new tab with a launcher (the + button); at the tab cap the active tab stays. */
export function newLauncherTab(state: TerminalsWorkspaceState): TerminalsWorkspaceState {
  if (state.tabs.length >= TERMINALS_MAX_TABS) return state;
  return addTab(state, LAUNCHER);
}

export type OpenOutcome = "focused" | "replaced_launcher" | "new_tab" | "tab_cap";

/**
 * Shows a terminal: a pane already showing it is focused (its tab activated, its zoom kept only if it is that pane), a
 * focused launcher in the active tab takes it, otherwise it opens in a new tab.
 */
export function openTerminal(state: TerminalsWorkspaceState, ref: TerminalRef): { readonly state: TerminalsWorkspaceState; readonly outcome: OpenOutcome } {
  const owners = withOwner(state.owners, ref.threadKey);
  const at = locateTerminal(state, ref);
  if (at) {
    const next = updateTab({ ...state, activeTabId: at.tabId, owners }, at.tabId, (tab) => ({ ...tab, layout: focusPane(tab.layout, at.paneId) }));
    return { state: next, outcome: "focused" };
  }
  const tab = activeTab(state);
  const focused = tab ? paneOf(tab.layout, tab.layout.focusedPaneId) : null;
  if (tab && focused?.content.kind === "launcher") {
    const result = setPaneContent(tab.layout, focused.id, terminalContent(ref));
    return { state: updateTab({ ...state, owners }, tab.id, (t) => ({ ...t, layout: result.state })), outcome: "replaced_launcher" };
  }
  // At the cap the terminal still counts as this workspace's (its owner stays watched), so the sidebar keeps it.
  if (state.tabs.length >= TERMINALS_MAX_TABS) return { state: owners === state.owners ? state : { ...state, owners }, outcome: "tab_cap" };
  return { state: addTab({ ...state, owners }, terminalContent(ref)), outcome: "new_tab" };
}

/** A terminal not shown yet has somewhere to go: the active tab's focused launcher, or room for one more tab. */
export function canOpenTerminal(state: TerminalsWorkspaceState): boolean {
  const tab = activeTab(state);
  const focused = tab ? paneOf(tab.layout, tab.layout.focusedPaneId) : null;
  return focused?.content.kind === "launcher" || state.tabs.length < TERMINALS_MAX_TABS;
}

/** Puts a new terminal beside a pane ("right" splits left/right, "down" splits top/bottom) and focuses it. */
export function splitWith(state: TerminalsWorkspaceState, tabId: string, paneId: string, direction: "right" | "down", ref: TerminalRef): { readonly state: TerminalsWorkspaceState; readonly ok: boolean } {
  const tab = state.tabs.find((t) => t.id === tabId);
  if (!tab) return { state, ok: false };
  const result = splitPane(tab.layout, paneId, direction === "right" ? "horizontal" : "vertical", terminalContent(ref), { maxPanes: TERMINALS_MAX_PANES });
  if (result.outcome !== "split") return { state, ok: false };
  return { state: updateTab({ ...state, owners: withOwner(state.owners, ref.threadKey) }, tabId, (t) => ({ ...t, layout: result.state })), ok: true };
}

/** The tab has room for another pane. */
export function canSplit(tab: TerminalsTab): boolean {
  return panesOf(tab.layout.root).length < TERMINALS_MAX_PANES;
}

/** Removes a pane. A tab whose last pane goes closes, unless it is the only tab, which keeps a launcher. */
export function removePane(state: TerminalsWorkspaceState, tabId: string, paneId: string): TerminalsWorkspaceState {
  const tab = state.tabs.find((t) => t.id === tabId);
  if (!tab || !paneOf(tab.layout, paneId)) return state;
  const result = closePane(tab.layout, paneId);
  if (result.action === "reset_last_pane" || result.action === "protected_last_pane") {
    return state.tabs.length > 1 ? closeTab(state, tabId) : updateTab(state, tabId, (t) => ({ ...t, title: null, layout: result.state }));
  }
  return updateTab(state, tabId, (t) => ({ ...t, layout: result.state }));
}

/** Closes a tab (its terminals keep running) and activates its right neighbour, else its left one. */
export function closeTab(state: TerminalsWorkspaceState, tabId: string): TerminalsWorkspaceState {
  const index = state.tabs.findIndex((t) => t.id === tabId);
  if (index < 0) return state;
  const tabs = state.tabs.filter((t) => t.id !== tabId);
  const activeTabId = state.activeTabId !== tabId ? state.activeTabId : (tabs[index] ?? tabs[index - 1])?.id ?? null;
  return { ...state, tabs, activeTabId };
}

export function activateTab(state: TerminalsWorkspaceState, tabId: string): TerminalsWorkspaceState {
  return state.activeTabId === tabId || !state.tabs.some((t) => t.id === tabId) ? state : { ...state, activeTabId: tabId };
}

export function renameTab(state: TerminalsWorkspaceState, tabId: string, title: string | null): TerminalsWorkspaceState {
  const clean = title?.trim() ? title.trim().slice(0, 80) : null;
  return updateTab(state, tabId, (t) => (t.title === clean ? t : { ...t, title: clean }));
}

export function focusPaneIn(state: TerminalsWorkspaceState, tabId: string, paneId: string): TerminalsWorkspaceState {
  return updateTab(state, tabId, (t) => {
    const layout = focusPane(t.layout, paneId);
    return layout === t.layout ? t : { ...t, layout };
  });
}

/** Cmd+Shift+Enter: zooms the pane (the focused one by default) or restores the split. */
export function toggleZoom(state: TerminalsWorkspaceState, tabId: string, paneId?: string): TerminalsWorkspaceState {
  return updateTab(state, tabId, (t) => {
    const layout = toggleMaximizePane(t.layout, paneId ?? t.layout.focusedPaneId);
    return layout === t.layout ? t : { ...t, layout };
  });
}

export function resizeSplit(state: TerminalsWorkspaceState, tabId: string, splitId: string, weights: readonly [number, number]): TerminalsWorkspaceState {
  return updateTab(state, tabId, (t) => {
    const layout = updateSplitWeights(t.layout, splitId, weights);
    return layout === t.layout ? t : { ...t, layout };
  });
}

/** Cmd+Shift+=: every pane of the tab gets an equal share. */
export function equalizeTab(state: TerminalsWorkspaceState, tabId: string): TerminalsWorkspaceState {
  return updateTab(state, tabId, (t) => {
    const layout = equalizeSplitPanes(t.layout);
    return layout === t.layout ? t : { ...t, layout };
  });
}

/** Cmd+Option+arrow focuses the pane beside `paneId`, with Shift the two trade places and `paneId` keeps the focus. */
export function movePaneFocusIn(state: TerminalsWorkspaceState, tabId: string, paneId: string, kind: "focus" | "swap", direction: MuxPaneDirection): TerminalsWorkspaceState {
  return updateTab(state, tabId, (t) => {
    const other = adjacentPaneId(t.layout, paneId, direction);
    if (other === null) return t;
    const layout = kind === "focus" ? focusPane(t.layout, other) : movePane(t.layout, paneId, other, "center").state;
    return layout === t.layout ? t : { ...t, layout };
  });
}

/** A restart's new PTY takes the old one's pane. */
export function replaceTerminal(state: TerminalsWorkspaceState, from: TerminalRef, to: TerminalRef): TerminalsWorkspaceState {
  const at = locateTerminal(state, from);
  if (!at) return state;
  return updateTab({ ...state, owners: withOwner(state.owners, to.threadKey) }, at.tabId, (t) => ({ ...t, layout: setPaneContent(t.layout, at.paneId, terminalContent(to)).state }));
}

/**
 * Drops panes of terminals the host no longer lists (exists false; null means not known yet, so the pane stays) and
 * owner threads that list no terminal and show none. A tab left with only a launcher closes unless it is the last one.
 */
export function pruneWorkspace(
  state: TerminalsWorkspaceState,
  exists: (ref: TerminalRef) => boolean | null,
  ownerHasTerminals: (threadKey: string) => boolean | null,
): TerminalsWorkspaceState {
  let next = state;
  for (const entry of shownTerminals(state)) {
    if (exists(entry.ref) === false) next = removePane(next, entry.tabId, entry.paneId);
  }
  const shownOwners = new Set(shownTerminals(next).map((entry) => entry.ref.threadKey));
  const owners = next.owners.filter((key) => shownOwners.has(key) || ownerHasTerminals(key) !== false);
  return owners.length === next.owners.length ? next : { ...next, owners };
}

export const TERMINALS_WORKSPACE_VERSION = 1;

export function serializeTerminalsWorkspace(state: TerminalsWorkspaceState): string {
  return JSON.stringify({ version: TERMINALS_WORKSPACE_VERSION, ...state });
}

/** Reads a stored workspace; anything invalid (or a tab whose layout does not parse) is dropped, never thrown. */
export function parseTerminalsWorkspace(raw: string | null | undefined): TerminalsWorkspaceState {
  if (typeof raw !== "string" || raw.length === 0 || raw.length > 256_000) return EMPTY_TERMINALS_WORKSPACE;
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return EMPTY_TERMINALS_WORKSPACE;
  }
  if (!isRecord(value) || value.version !== TERMINALS_WORKSPACE_VERSION || !Array.isArray(value.tabs)) return EMPTY_TERMINALS_WORKSPACE;
  const tabs: TerminalsTab[] = [];
  const ids = new Set<string>();
  for (const item of value.tabs.slice(0, TERMINALS_MAX_TABS)) {
    if (!isRecord(item) || typeof item.id !== "string" || ids.has(item.id)) continue;
    const layout = parseMuxLayout(item.layout, { maxPanes: TERMINALS_MAX_PANES });
    if (!layout || panesOf(layout.root).some((pane) => pane.content.kind === "chat")) continue;
    ids.add(item.id);
    tabs.push({ id: item.id, title: typeof item.title === "string" && item.title.trim() ? item.title.trim().slice(0, 80) : null, layout });
  }
  const highest = tabs.reduce((max, tab) => Math.max(max, Number(tab.id.replace(/^tab-/, "")) || 0), 0);
  const nextTabId = typeof value.nextTabId === "number" && Number.isInteger(value.nextTabId) && value.nextTabId > highest ? value.nextTabId : highest + 1;
  const activeTabId = typeof value.activeTabId === "string" && ids.has(value.activeTabId) ? value.activeTabId : tabs[0]?.id ?? null;
  const owners = Array.isArray(value.owners) ? [...new Set(value.owners.filter((key): key is string => typeof key === "string" && key.length > 0))].slice(0, 200) : [];
  return { tabs, activeTabId, nextTabId, owners };
}
