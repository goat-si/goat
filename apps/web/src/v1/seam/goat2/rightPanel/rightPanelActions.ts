// Lightweight right-panel store actions and hooks kept separate from V1ThreadRightPanel.tsx so @v1/surfaces
// and cold-path thread/composer/sidebar modules never pull @pierre/trees, FileBrowserPanel, V1ChangesSurface,
// or PersistentThreadTerminalPanel into the entry chunk.
import { scopedThreadKey, scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId, type ScopedThreadRef } from "@goat/contracts";
import { useEffect } from "react";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { useMediaQuery } from "../../../hooks/useMediaQuery";
import { useStableCallback } from "../../../hooks/useStableCallback";
import { focusActivePanelTerminal } from "../../../lib/terminalFocus";
import { RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY } from "../../../rightPanelLayout";
import {
  selectThreadRightPanelState,
  useRightPanelStore,
  type RightPanelSurface,
} from "../../../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { retainViewedRightPanelThread } from "./viewedRightPanelThreads";

/** The thread whose panel this is; the new-thread page keeps its own panel (v1 keeps one for its draft thread too). */
export function rightPanelThreadRef(threadId: string | null): ScopedThreadRef {
  return scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId ?? "goat2-new-thread"));
}

/** Retains the active thread key for Goat2BrowserHost auto-reveal even before lazy V1ThreadRightPanel mounts. */
export function useRetainRightPanelThread(threadId: string | null): void {
  const panelKey = scopedThreadKey(rightPanelThreadRef(threadId));
  // ratchet-allow react-effect-hooks -- tracks the currently viewed thread so Goat2BrowserHost auto-reveals agent tabs only for the active thread
  useEffect(() => retainViewedRightPanelThread(panelKey), [panelKey]);
}

export function useThreadRightPanel(threadId: string | null) {
  const ref = rightPanelThreadRef(threadId);
  // Booleans only: the thread view (ThreadMode) uses this hook, and a tab opening or closing must not re-render it.
  const open = useRightPanelStore((s) => selectThreadRightPanelState(s.byThreadKey, ref).isOpen);
  const savedMaximized = useRightPanelStore(
    (s) => selectThreadRightPanelState(s.byThreadKey, ref).maximized === true,
  );
  const sheet = useMediaQuery(RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY) && !savedMaximized;
  const maximized = open && savedMaximized;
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
    if (!open) return;
    useRightPanelStore.getState().setMaximized(ref, !maximized);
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
export function registerThreadSurfaceCloser(
  ref: ScopedThreadRef,
  closer: ThreadSurfaceCloser,
): () => void {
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
