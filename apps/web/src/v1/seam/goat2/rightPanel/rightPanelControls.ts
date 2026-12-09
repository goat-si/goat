// Right-panel controls (P4-C entry split): the panel's thread ref, its open/close/toggle actions and useThreadRightPanel.
// The thread view, keyboard shortcuts and timeline rows use these at boot; the panel itself (V1ThreadRightPanel.tsx, with
// its Files, Changes, Terminal and Pull Requests surfaces) is a deferred surface loaded after the first frame.
import { scopedThreadKey, scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId, type ScopedThreadRef } from "@goat/contracts";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { useMemo } from "react";
import type { RightPanelLauncherSurface } from "../../../components/rightPanelSurfaceAvailability";
import { requestWorkspaceFocus } from "../../../lib/workspaceFocus";
import { useMediaQuery } from "../../../hooks/useMediaQuery";
import { useStableCallback } from "../../../hooks/useStableCallback";
import { RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY } from "../../../rightPanelLayout";
import { selectThreadRightPanelState, useRightPanelStore, type RightPanelSurface } from "../../../rightPanelStore";
import { focusActivePanelTerminal } from "../../../lib/terminalFocus";
import { previewBridge } from "../../../components/preview/previewBridge";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
/** The thread whose panel this is; the new-thread page keeps its own panel (v1 keeps one for its draft thread too). */
export function rightPanelThreadRef(threadId: string | null): ScopedThreadRef {
  return scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId ?? "goat2-new-thread"));
}

/** Live v1 launcher surfaces (includes Stage 1 Device; pull requests appear when host forge capability is active). */
export const OFFERED_SURFACES: ReadonlySet<RightPanelLauncherSurface> = new Set([
  "browser",
  "terminal",
  "files",
  "diff",
  "device",
]);
export const OFFERED_SURFACES_WITH_FORGE: ReadonlySet<RightPanelLauncherSurface> = new Set([
  "browser",
  "terminal",
  "files",
  "diff",
  "pullRequests",
  "device",
]);
export const OFFERED_SURFACES_WITH_LINKED_PR: ReadonlySet<RightPanelLauncherSurface> = new Set([
  "browser",
  "terminal",
  "files",
  "diff",
  "pullRequest",
  "pullRequests",
  "device",
]);

export function offeredRightPanelSurfaces(options: {
  readonly forgeEnabled: boolean;
  readonly hasLinkedPr: boolean;
}): ReadonlySet<RightPanelLauncherSurface> {
  if (!options.forgeEnabled) return OFFERED_SURFACES;
  return options.hasLinkedPr ? OFFERED_SURFACES_WITH_LINKED_PR : OFFERED_SURFACES_WITH_FORGE;
}

export function useThreadRightPanel(threadId: string | null, fullPane = false) {
  const ref = useMemo(() => rightPanelThreadRef(threadId), [threadId]);
  // Booleans only: the thread view (ThreadMode) uses this hook, and a tab opening or closing must not re-render it.
  const open = useRightPanelStore((s) => selectThreadRightPanelState(s.byThreadKey, ref).isOpen);
  const savedMaximized = useRightPanelStore((s) => selectThreadRightPanelState(s.byThreadKey, ref).maximized === true);
  const sheet = useMediaQuery(RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY) && !savedMaximized && !fullPane;
  const maximized = open && (fullPane || savedMaximized);
  // v1 useRightPanelActions.ts:170-184, 222-231, 248-252.
  const close = useStableCallback(() => {
    const store = useRightPanelStore.getState();
    store.setMaximized(ref, false);
    store.close(ref);
  });
  const toggle = useStableCallback(() => {
    if (open) close();
    else {
      useRightPanelStore.getState().toggleVisibility(ref);
      focusActivePanelTerminal(ref);
    }
  });
  const toggleMaximized = useStableCallback(() => {
    toggleThreadRightPanelMaximized(threadId);
  });
  const openAgents = useStableCallback((selectedAgentKey?: string) => {
    if (threadId !== null) useRightPanelStore.getState().openAgents(ref, selectedAgentKey);
  });
  return { ref, open, maximized, sheet, close, toggle, toggleMaximized, openAgents };
}

/** Imperative right-panel toggles for app-level daily keyboard shortcuts (Cmd+Alt+B / Cmd+\, Cmd+D, Cmd+W). */
export function toggleThreadRightPanel(threadId: string | null): void {
  const ref = rightPanelThreadRef(threadId);
  const store = useRightPanelStore.getState();
  const state = selectThreadRightPanelState(store.byThreadKey, ref);
  if (state.isOpen) {
    store.setMaximized(ref, false);
    store.close(ref);
  } else {
    store.toggleVisibility(ref);
    focusActivePanelTerminal(ref);
  }
}

export function toggleThreadDiffPanel(threadId: string | null): void {
  useRightPanelStore.getState().toggle(rightPanelThreadRef(threadId), "diff");
}

/**
 * Cmd+Shift+J (`preview.toggle`), GOAT 1 useRightPanelActions.ts:186-199 togglePreviewPanel @ 916b5ccc1b2: a panel showing
 * a Browser tab closes (not maximized); otherwise the panel opens on the Browser tab it last showed, else the first
 * Browser tab, else a new one. GOAT 1 floats the closed tab into its mini player; GOAT 2 has no floating browser, so the
 * tab stays in the strip. False when this window has no built-in browser (GOAT 1 then says "Preview is desktop-only").
 */
export function toggleThreadBrowser(threadId: string | null): boolean {
  if (!previewBridge) return false;
  const ref = rightPanelThreadRef(threadId);
  const store = useRightPanelStore.getState();
  const state = selectThreadRightPanelState(store.byThreadKey, ref);
  const active = state.surfaces.find((surface) => surface.id === state.activeSurfaceId);
  if (state.isOpen && active?.kind === "preview") {
    store.setMaximized(ref, false);
    store.close(ref);
  } else if (!state.isOpen && active?.kind === "preview") {
    store.toggleVisibility(ref);
  } else {
    store.toggle(ref, "preview");
  }
  return true;
}

/** Opens the thread's Pull Requests list tab in the right panel (S12 / P3-G). */
export function openThreadPullRequestsList(threadId: string | null): void {
  useRightPanelStore.getState().open(rightPanelThreadRef(threadId), "pull-requests");
}

/** Opens a specific Pull Request detail tab in the right panel (S12 / P3-G). */
export function openThreadPullRequest(threadId: string | null, summary: PullRequestSummary): void {
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef(threadId), {
    projectId: "forge",
    host: summary.host,
    repository: summary.repository,
    number: summary.number,
    url: summary.url,
  });
}

type ThreadSurfaceCloser = (surface: RightPanelSurface) => void;
const threadSurfaceClosers = new Map<string, ThreadSurfaceCloser>();

/** Registers the mounted right panel's surface closer (terminalSurfaceCloses) for imperative Cmd+W closes. */
export function registerThreadSurfaceCloser(ref: ScopedThreadRef, closer: ThreadSurfaceCloser): () => void {
  const key = scopedThreadKey(ref);
  threadSurfaceClosers.set(key, closer);
  return () => {
    if (threadSurfaceClosers.get(key) === closer) threadSurfaceClosers.delete(key);
  };
}

/** Closes the active non-side-chat tab in the thread's right panel (or closes an empty open panel). Side-chat tabs
 * return false so ThreadMode's sideChat close flow (with close confirmation + archive) handles them. Terminal tabs
 * route through the registered terminalSurfaceCloses handler so close confirmation and host PTY termination run. */
export function closeThreadRightPanelTab(threadId: string | null): boolean {
  const ref = rightPanelThreadRef(threadId);
  const store = useRightPanelStore.getState();
  const state = selectThreadRightPanelState(store.byThreadKey, ref);
  if (!state.isOpen) return false;
  const active = state.surfaces.find((surface) => surface.id === state.activeSurfaceId) ?? null;
  if (active?.kind === "side-chat") return false;
  if (active) {
    const registered = threadSurfaceClosers.get(scopedThreadKey(ref));
    if (registered) {
      registered(active);
      return true;
    }
    // Never drop a terminal tab directly without its terminalSurfaceCloses handler (which confirms and sends
    // terminal_close to the host); still return true so Cmd+W prevents closing the app window.
    if (active.kind === "terminal") return true;
    store.closeSurface(ref, active.id);
    return true;
  }
  store.setMaximized(ref, false);
  store.close(ref);
  return true;
}

export function toggleThreadRightPanelMaximized(threadId: string | null): boolean {
  const ref = rightPanelThreadRef(threadId);
  const store = useRightPanelStore.getState();
  const state = selectThreadRightPanelState(store.byThreadKey, ref);
  if (!state.isOpen) return false;
  if (!state.maximized) requestWorkspaceFocus({ area: "panel" });
  store.setMaximized(ref, !state.maximized);
  return true;
}
