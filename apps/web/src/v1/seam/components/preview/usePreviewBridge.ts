// Seam (P3-B slice 1): replaces v1 apps/web/src/components/preview/usePreviewBridge.ts @916b5ccc1b2 (200 lines).
// v1's hook, called by HostedBrowserWebview for each hosted tab, listens to the desktop's tab state and (1) clears the
// agent pointer on navigation, (2) keeps a hidden guest painting while the desktop captures it, (3) applies the state to
// previewStateStore and records the favicon, (4) reports navigation to v1's preview server (previewEnvironment.
// reportStatus). GOAT 2 keeps (2) and (3) with v1's code: createCaptureActivity, projectDesktopState and
// projectDesktopNavStatus are verbatim (usePreviewBridge.ts:19-42, 124-158), applying into the local tab registry
// (seam/previewStateStore.ts, which also holds the favicon v1 kept in browserFaviconStore). There is no preview server
// to report to and no agent pointer stream in slice 1 (plan D2: agent pointer = P3-S/P3-K wiring), so (1) and (4) are
// not carried. docs/PROVENANCE.md bridge table.
import type { DesktopPreviewTabState, PreviewSessionSnapshot, ScopedThreadRef } from "@goat2/contracts";
import { useEffect, useEffectEvent } from "react";

import { acquireBrowserSurfaceActivity } from "../../../browser/browserSurfaceStore";
import { applyPreviewDesktopState, type DesktopPreviewOverlay } from "../../previewStateStore";
import { previewBridge } from "./previewBridge";

function originOf(url: string): string | null {
  try {
    return new URL(url).origin;
  } catch {
    return null;
  }
}

/**
 * Keeps a hidden guest painting behind the app while the desktop host captures it; Electron
 * composites no offscreen guest, so its screenshot or stream would otherwise never finish.
 */
export function createCaptureActivity(tabId: string) {
  let release: (() => void) | null = null;
  const update = (capturing: boolean) => {
    if (capturing && !release) release = acquireBrowserSurfaceActivity(tabId);
    else if (!capturing && release) {
      release();
      release = null;
    }
  };
  return { update, release: () => update(false) };
}

/** Goat2BrowserHost (v1 ElectronBrowserHost) owns webview lifetime. */
export function usePreviewBridge(input: {
  threadRef: ScopedThreadRef;
  tabId: string;
  runtimeTabId: string;
  serverDriven?: boolean;
}): void {
  const { threadRef, tabId, runtimeTabId } = input;
  const { environmentId, threadId } = threadRef;
  const handleStateChange = useEffectEvent(
    (changedTabId: string, state: DesktopPreviewTabState, activity: ReturnType<typeof createCaptureActivity>) => {
      if (changedTabId !== runtimeTabId) return;
      activity.update(state.capturing);
      applyPreviewDesktopState({ environmentId, threadId }, tabId, projectDesktopState(state));
    },
  );
  useEffect(() => {
    if (!previewBridge || typeof window === "undefined") return;
    const activity = createCaptureActivity(runtimeTabId);
    const unsubscribe = previewBridge.onStateChange((changedTabId, state) =>
      handleStateChange(changedTabId, state, activity),
    );
    return () => {
      unsubscribe();
      activity.release();
    };
  }, [runtimeTabId, environmentId, threadId, tabId]);
}

function projectDesktopNavStatus(
  status: DesktopPreviewTabState["navStatus"],
): PreviewSessionSnapshot["navStatus"] {
  switch (status.kind) {
    case "Idle":
      return { _tag: "Idle" };
    case "LoadFailed":
      return {
        _tag: "LoadFailed",
        url: status.url,
        title: status.title,
        code: status.code,
        description: status.description,
      };
    default:
      return { _tag: status.kind, url: status.url, title: status.title };
  }
}

export function projectDesktopState(state: DesktopPreviewTabState): DesktopPreviewOverlay {
  const navOrigin = state.navStatus.kind === "Idle" ? null : originOf(state.navStatus.url);
  return {
    hasWebContents: state.webContentsId !== null,
    navStatus: projectDesktopNavStatus(state.navStatus),
    canGoBack: state.canGoBack,
    canGoForward: state.canGoForward,
    loading: state.navStatus.kind === "Loading",
    zoomFactor: state.zoomFactor,
    pictureInPicture: state.pictureInPicture,
    colorScheme: state.colorScheme,
    audioMuted: state.audioMuted,
    audible: state.audible,
    downloading: state.downloading === true,
    controller: state.controller,
    unresponsive: state.unresponsive === true,
    slowLoading: state.slowLoading === true,
    responsivenessKnown: typeof state.unresponsive === "boolean",
    capturing: state.capturing === true,
    captureKnown: typeof state.capturing === "boolean",
    updatedAt: state.updatedAt,
    favicon: state.favicon && originOf(state.favicon.pageUrl) === navOrigin ? state.favicon : null,
  };
}
