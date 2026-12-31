// Cmd+Shift+T follows GOAT 1 ReopenClosedViewShortcut.tsx and reopenClosedView.ts @916b5ccc1b2.
// The panel store already records closed tabs. Goat2BrowserHost must capture browser snapshots
// before previewStateStore drops their page, profile and viewport.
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

/** Exclude agent and idle-sweep closes from the user's reopen history. */
export function closeWithoutReopenRecord(close: () => void): void {
  programmaticClose += 1;
  try {
    close();
  } finally {
    programmaticClose -= 1;
  }
}

// Skip tabs without a page. Record the active tab last so it reopens first, even when
// the panel store already recorded it as a different kind of tab.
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
      panels.openAgents(ref, surface.selectedAgentKey, surface.threadId, surface.history);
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
    case "goat-app":
      panels.openGoatApp(ref, { appId: surface.appId, title: surface.title, slot: surface.slot });
      return true;
    default:
      panels.open(ref, surface.kind);
      return true;
  }
}

// Skip unknown threads, discard foreign or open entries and defer workspace files without a folder.
// Return the restored tab's thread id so the caller can show it.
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

