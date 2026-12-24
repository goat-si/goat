// GOAT 2: reopen the last closed right-panel tab (Cmd+Shift+T, `view.reopenClosed`), GOAT 1's
// ReopenClosedViewShortcut.tsx + reopenClosedView.ts @ 916b5ccc1b2. The lifted closedViewStore and rightPanelStore already
// remember closed panel tabs (rightPanelStore.ts closeRevision subscriber); this module adds what GOAT 2's browser needs
// and the reopen itself:
// - rememberClosedBrowserTabs: a Browser tab a person closed is remembered with its page, as v1 closePreviewSession.ts:44
//   remembers the closed session's snapshot. GOAT 2 keeps a tab's page in previewStateStore (not a server session), so
//   Goat2BrowserHost calls this before it drops the closed tabs' state.
// - reopenClosedRightPanelView: v1 planNextReopen (newest first; an entry of another environment is dropped, one whose
//   thread is not known here is kept and skipped, one already open is dropped) and v1 reopenClosedView (a browser entry
//   opens a new Browser tab at its page, profile and viewport; a Files / file entry needs the thread's folder, else it
//   waits at the back of the list, v1 `defer`). Returns the thread whose tab came back, so the caller shows that thread
//   (v1 navigates to it).
import { parseScopedThreadKey } from "../scopedThreadKey.ts";
import type { ScopedThreadRef } from "@goat2/contracts";

import { type ClosedView, type ClosedViewEntry, useClosedViewStore } from "../closedViewStore";
import { randomUUID } from "../lib/utils";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import {
  goat2PreviewSnapshot,
  openGoat2BrowserTab,
  readGoat2ThreadBrowser,
  setGoat2BrowserTabViewport,
} from "../previewStateStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";

let programmaticClose = 0;

/** Runs a close that no person asked for (an agent closing its tab, the idle-tab sweep): its Browser tabs are not
 * remembered for reopening (v1 remembers only closePreviewSession, a person's close). */
export function closeWithoutReopenRecord(close: () => void): void {
  programmaticClose += 1;
  try {
    close();
  } finally {
    programmaticClose -= 1;
  }
}

/** Remembers the Browser tabs a person closed (closeByPerson: the store counted a close action), each with the page it
 * showed; tabs that never loaded a page are not remembered (v1 remembers a snapshot only when it has one). The tab that
 * was showing comes back first, as rightPanelStore remembers panel tabs (active last): a showing Browser tab is
 * remembered last, and when the showing tab was another kind, its entry is moved back in front of these. */
export function rememberClosedBrowserTabs(
  threadKey: string,
  tabIds: readonly string[],
  closeByPerson: boolean,
  activeSurfaceIdBefore: string | null = null,
): void {
  if (!closeByPerson || programmaticClose > 0 || tabIds.length === 0) return;
  const threadRef = parseScopedThreadKey(threadKey);
  if (!threadRef) return;
  const browser = readGoat2ThreadBrowser(threadRef);
  const showing = (tabId: string) => "browser:" + tabId === activeSurfaceIdBefore;
  const ordered = [...tabIds.filter((tabId) => !showing(tabId)), ...tabIds.filter(showing)];
  let remembered = false;
  for (const tabId of ordered) {
    const tab = browser.tabs[tabId];
    if (!tab) continue;
    const snapshot = goat2PreviewSnapshot(threadRef.threadId, tab, browser.desktopByTabId[tabId] ?? null, browser.viewportByTabId[tabId]);
    if (snapshot.navStatus._tag === "Idle") continue;
    useClosedViewStore.getState().remember({
      kind: "browser",
      threadRef,
      snapshot: tab.profileId === undefined ? snapshot : { ...snapshot, profileId: tab.profileId },
    });
    remembered = true;
  }
  if (!remembered || activeSurfaceIdBefore === null || activeSurfaceIdBefore.startsWith("browser:")) return;
  const store = useClosedViewStore.getState();
  const showingEntry = store.entries.find(
    (entry) => entry.kind === "panel-tab" && entry.surface.id === activeSurfaceIdBefore && entry.threadRef.threadId === threadRef.threadId && entry.threadRef.environmentId === threadRef.environmentId,
  );
  if (showingEntry?.kind === "panel-tab") store.remember({ kind: "panel-tab", threadRef: showingEntry.threadRef, surface: showingEntry.surface });
}

export interface ReopenThreadFacts {
  /** The thread is known on this device (its card is here and not archived). */
  readonly known: boolean;
  /** The thread has a workspace folder (Files and file tabs need one, v1 `workspaceAvailable`). */
  readonly hasWorkspace: boolean;
}

function alreadyOpen(entry: ClosedViewEntry): boolean {
  const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, entry.threadRef);
  return entry.kind === "panel-tab"
    ? panel.isOpen && panel.surfaces.some((surface) => surface.id === entry.surface.id)
    : panel.surfaces.some((surface) => surface.kind === "preview" && surface.resourceId === entry.snapshot.tabId);
}

function restore(view: ClosedView, hasWorkspace: boolean): boolean {
  const panels = useRightPanelStore.getState();
  const ref: ScopedThreadRef = view.threadRef;
  if (view.kind === "browser") {
    const snapshot = view.snapshot;
    const url = snapshot.navStatus._tag === "Idle" ? null : snapshot.navStatus.url;
    const tabId = randomUUID();
    openGoat2BrowserTab(ref, tabId, url, undefined, snapshot.profileId);
    if (snapshot.viewport) setGoat2BrowserTabViewport(ref, tabId, snapshot.viewport);
    panels.openBrowser(ref, tabId);
    return true;
  }
  const surface = view.surface;
  if (!hasWorkspace && (surface.kind === "files" || (surface.kind === "file" && !surface.attachment))) return false;
  switch (surface.kind) {
    case "preview":
      if (surface.resourceId !== null) return false;
      panels.openBrowser(ref, null);
      return true;
    case "file":
      if (surface.attachment) panels.openAttachment(ref, surface.attachment, surface.threadId);
      else {
        panels.openFile(ref, surface.relativePath, surface.revealLine ?? undefined);
        if (typeof surface.folderTrail === "string") panels.navigateFolder(ref, surface.id, surface.relativePath, surface.folderTrail);
      }
      return true;
    case "files": {
      const rootAlreadyExists = selectThreadRightPanelState(panels.byThreadKey, ref).surfaces.some((current) => current.kind === "files");
      panels.open(ref, "files");
      if (!rootAlreadyExists && typeof surface.folderTrail === "string") panels.navigateFolder(ref, surface.id, "", surface.folderTrail);
      return true;
    }
    case "device":
      if (surface.target) {
        panels.openDevice(ref, surface.target);
        if (surface.title) panels.renameDevice(ref, surface.id, surface.title);
      } else panels.open(ref, "device");
      return true;
    case "pull-request":
      panels.openPullRequest(ref, surface);
      return true;
    case "agents":
      panels.openAgents(ref, surface.selectedAgentKey, surface.threadId);
      return true;
    case "diff":
      panels.openDiff(ref, surface.threadId);
      return true;
    case "media":
      panels.openMedia(ref, { threadId: surface.threadId, attachmentId: surface.attachmentId, title: surface.title });
      return true;
    case "artifact":
      panels.openArtifact(ref, { artifactId: surface.artifactId, machine: surface.machine, title: surface.title, version: surface.version ?? null });
      return true;
    default:
      panels.open(ref, surface.kind);
      return true;
  }
}

/**
 * Reopens the most recently closed right-panel tab whose thread is known here, and returns that thread's id (the id
 * the panel is keyed by), or null when nothing could be reopened.
 */
export function reopenClosedRightPanelView(facts: (threadId: string) => ReopenThreadFacts): string | null {
  const store = useClosedViewStore.getState();
  for (const entry of [...store.entries]) {
    if (entry.threadRef.environmentId !== GOAT2_ENVIRONMENT_ID) {
      store.remove(entry.id);
      continue;
    }
    const owner = facts(entry.threadRef.threadId);
    if (!owner.known) continue;
    if (alreadyOpen(entry)) {
      store.remove(entry.id);
      continue;
    }
    if (!restore(entry, owner.hasWorkspace)) {
      store.defer(entry.id);
      return null;
    }
    store.remove(entry.id);
    return entry.threadRef.threadId;
  }
  return null;
}

/** True when there is a closed tab to reopen (v1 ReopenClosedViewShortcut claims the chord only then). */
export function hasClosedRightPanelViews(): boolean {
  return useClosedViewStore.getState().entries.length > 0;
}

