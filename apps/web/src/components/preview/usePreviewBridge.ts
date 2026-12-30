// The local tab registry holds navigation state and the favicon together.
// Capture and state projection derive from v1 usePreviewBridge.ts at 916b5ccc1b2.
import type { DesktopPreviewTabState, PreviewSessionSnapshot, ScopedThreadRef } from "@goat2/contracts";
import { useEffect, useEffectEvent } from "react";

import { acquireBrowserSurfaceActivity } from "../../browser/browserSurfaceStore";
import { applyPreviewDesktopState, type DesktopPreviewOverlay } from "../../previewStateStore";
import { previewBridge } from "./previewBridge";

function originOf(url: string): string | null {
  try {
    return new URL(url).origin;
  } catch {
    return null;
  }
}

/** Keep hidden guests painting during capture. Electron skips offscreen guests, stalling capture. */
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
