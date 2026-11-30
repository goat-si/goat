// GOAT 2 Browser tab body (P3-B slice 1; plan D7-D9). The role of v1 apps/web/src/components/preview/PreviewView.tsx
// @916b5ccc1b2 :860-1104 (render) and :158-360 (state and handlers), reduced to this slice: the lifted PreviewChromeRow
// (Back / Forward / Refresh-Stop + PreviewAddressBar) and the lifted BrowserSurfaceSlot, where Goat2BrowserHost places
// the tab's <webview>. Values and handler logic are v1's for a desktop (non-server) tab:
// - navigation status, url, loading, back/forward, refresh disabled: PreviewView.tsx:190-200 (previewNavigationStatus);
// - submit: handleSubmitUrl :246-256 (resolveAddressBarInput with the search engine from client settings,
//   reportPreviewAddressError) -> navigateToResolvedUrl :211-219 (bridge.navigate on the tab). A tab without a page yet
//   ("browser:new", plan D7) becomes a real tab on its first submit: a registry entry with the URL as its first page
//   and rightPanelStore.openBrowser (v1 openUrlInPreview -> openBrowser, openFileInPreview.ts:99-100); the host then
//   starts its guest at that URL;
// - Back/Forward/Refresh/Stop: :270-282, :351-359; Stop is offered because GOAT 2's bridge has stopLoading;
// - address tab results: v1 activatePreviewAddressTab (activate the tab's surface when it is still open);
// - the address bar of a new tab takes focus (v1 focusUrlNonce, set when a new browser surface opens).
// GOAT 2 additions: Ask (PRD browser.md: gray rounded pill at the right end of the address row) is passed as
// trailingActions and hands the page to the thread's composer (onAsk); it is absent when the panel has no thread
// composer.
// Slice 2b: Capture (click = screenshot, Shift-click = record, click again = stop) is v1's handleCapture
// (previewCapture.ts) with v1's props (:943-946: onCapture for a desktop tab, captureDisabled without desktop state or on
// a failed load, recording while the tab's recording runs; recordingRuntimeTabId :127, :162-167). v1 shows its toasts
// from one ToastProvider at the app root; the thread view has none, so the visible Browser tab mounts one beside its
// content (one at a time: only the active tab is visible).
// Not yet (plan D9): empty state, unreachable page, find bar, zoom indicator, ⋯ menu, annotate, picture-in-picture;
// PreviewChromeRow renders nothing for the handlers it is not given.
import type { ScopedThreadRef } from "@goat/contracts";
import { resolveAddressBarInput, resolveSearchUrlTemplate } from "@goat/shared/preview";
import { useState } from "react";

import { BrowserSurfaceSlot } from "../../../browser/BrowserSurfaceSlot";
import {
  findActiveBrowserRecordingRuntimeTabId,
  useActiveBrowserRecordingTabIds,
} from "../../../browser/browserRecording";
import { PreviewChromeRow } from "../../../components/preview/PreviewChromeRow";
import { previewBridge } from "../../../components/preview/previewBridge";
import { reportPreviewAddressError } from "../../../components/preview/previewAddressError";
import { previewNavigationStatus } from "../../../components/preview/previewEmptyStateLogic";
import { Button } from "../../../components/ui/button";
import { ToastProvider } from "../../../components/ui/toast";
import { useHasAppRootToastProvider } from "../V1AppRootOverlay";
import { getClientSettings } from "../../../hooks/useSettings";
import { randomUUID } from "../../../lib/utils";
import { type RightPanelSurface, useRightPanelStore } from "../../../rightPanelStore";
import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
import { goat2PreviewSnapshot, openGoat2BrowserTab, useGoat2ThreadBrowser } from "../../previewStateStore";
import { goat2RuntimeTabId } from "./Goat2BrowserHost";
import { handlePreviewCapture } from "./previewCapture";

/** The page Ask hands to the thread's composer. */
export interface Goat2BrowserAskPage {
  readonly url: string;
  readonly title: string;
}

const NO_HISTORY: ReadonlyArray<{ url: string; title?: string }> = [];

interface V1BrowserTabProps {
  readonly threadRef: ScopedThreadRef;
  /** The surface's preview resource id; null for the "browser:new" placeholder. */
  readonly tabId: string | null;
  /** The panel is open with this tab active (v1 PreviewViewProps.visible). */
  readonly visible: boolean;
  /** The thread's right panel surfaces (address bar tab results). */
  readonly surfaces: ReadonlyArray<RightPanelSurface>;
  /** Ask about this page in the thread's composer; absent when there is no composer (Ask is hidden). */
  readonly onAsk?: ((page: Goat2BrowserAskPage) => void) | undefined;
}

// v1's app root provides appAtomRegistry to atom hooks; GOAT 2's does not, so the tab provides it (as V1ThreadTerminal
// does) for useActiveBrowserRecordingTabIds, which reads the index browserRecording.ts publishes there.
export function V1BrowserTab(props: V1BrowserTabProps) {
  return (
    <AppAtomRegistryProvider>
      <V1BrowserTabBody {...props} />
    </AppAtomRegistryProvider>
  );
}

function V1BrowserTabBody(props: V1BrowserTabProps) {
  const { threadRef, tabId, visible } = props;
  const hasAppRootToast = useHasAppRootToastProvider();
  const browser = useGoat2ThreadBrowser(threadRef);
  const tab = tabId ? (browser.tabs[tabId] ?? null) : null;
  const runtimeTabId = tabId ? goat2RuntimeTabId(threadRef, tabId) : null;
  // v1 PreviewView.tsx:127, :162-167.
  const activeRecordingTabIds = useActiveBrowserRecordingTabIds();
  const recordingRuntimeTabId =
    tabId && runtimeTabId
      ? activeRecordingTabIds.has(runtimeTabId)
        ? runtimeTabId
        : findActiveBrowserRecordingRuntimeTabId(threadRef, tabId)
      : null;
  const desktopOverlay = tabId ? (browser.desktopByTabId[tabId] ?? null) : null;
  const snapshot = tab
    ? goat2PreviewSnapshot(threadRef.threadId, tab, null, tabId ? browser.viewportByTabId[tabId] : undefined)
    : null;
  // v1 PreviewView.tsx:193-200.
  const navStatus = previewNavigationStatus(snapshot, desktopOverlay?.navStatus);
  const url = navStatus._tag === "Idle" ? "" : navStatus.url;
  const loading = navStatus._tag === "Loading" || (desktopOverlay?.loading ?? false);
  const canGoBack = desktopOverlay?.canGoBack ?? snapshot?.canGoBack ?? false;
  const canGoForward = desktopOverlay?.canGoForward ?? snapshot?.canGoForward ?? false;
  const refreshDisabled = navStatus._tag === "Idle";
  const showEmptyState = navStatus._tag === "Idle";
  const isUnreachable = navStatus._tag === "LoadFailed"; // v1 :199
  // v1 focusUrlNonce: a new tab's address bar takes focus when it opens.
  const [focusUrlNonce] = useState<number | undefined>(() => (tabId === null ? 1 : undefined));

  const navigateToResolvedUrl = async (resolvedUrl: string) => {
    if (tab && runtimeTabId && previewBridge) {
      await previewBridge.navigate(runtimeTabId, resolvedUrl);
      return;
    }
    // No page yet: the tab starts at this URL once the host attaches its guest.
    const nextTabId = tabId ?? randomUUID();
    openGoat2BrowserTab(threadRef, nextTabId, resolvedUrl);
    if (tabId === null) useRightPanelStore.getState().openBrowser(threadRef, nextTabId);
  };
  const handleSubmitUrl = async (next: string) => {
    try {
      const resolved = resolveAddressBarInput(next, resolveSearchUrlTemplate(getClientSettings()));
      await navigateToResolvedUrl(resolved);
    } catch (error) {
      reportPreviewAddressError(error);
    }
  };
  const handleRefresh = () => {
    if (previewBridge && runtimeTabId) void previewBridge.refresh(runtimeTabId);
  };
  const handleStopLoading = () => {
    if (runtimeTabId) void previewBridge?.stopLoading?.(runtimeTabId);
  };
  const canStopLoading = Boolean(previewBridge?.stopLoading);
  const handleBack = () => {
    if (previewBridge && runtimeTabId) void previewBridge.goBack(runtimeTabId);
  };
  const handleForward = () => {
    if (previewBridge && runtimeTabId) void previewBridge.goForward(runtimeTabId);
  };
  const handleCapture = (record: boolean) =>
    handlePreviewCapture({ bridge: previewBridge, runtimeTabId, tabId, threadRef, recordingRuntimeTabId }, record);
  const activateAddressTab = (targetTabId: string) => {
    const surface = props.surfaces.find((entry) => entry.kind === "preview" && entry.resourceId === targetTabId);
    if (!surface || !browser.tabs[targetTabId]) return false;
    useRightPanelStore.getState().activateSurface(threadRef, surface.id);
    return true;
  };
  const addressTabs = props.surfaces.flatMap((surface) => {
    if (surface.kind !== "preview" || !surface.resourceId) return [];
    const entry = browser.tabs[surface.resourceId];
    if (!entry) return [];
    const session = goat2PreviewSnapshot(
      threadRef.threadId,
      entry,
      browser.desktopByTabId[surface.resourceId] ?? null,
      undefined,
    );
    if (session.navStatus._tag === "Idle") return [];
    return [{ tabId: session.tabId, url: session.navStatus.url, title: session.navStatus.title }];
  });
  const onAsk = props.onAsk;
  const ask = onAsk ? (
    <Button
      variant="secondary"
      size="xs"
      className="shrink-0 rounded-full px-2.5 before:rounded-full"
      type="button"
      disabled={url === ""}
      data-browser-ask=""
      onClick={() => {
        if (url === "") return;
        onAsk({ url, title: navStatus._tag === "Idle" ? "" : navStatus.title });
      }}
    >
      Ask
    </Button>
  ) : null;

  return (
    <div className="flex min-h-0 flex-1 flex-col bg-background" data-preview-view data-goat2-browser-tab={tabId ?? "new"}>
      <PreviewChromeRow
        addressKey={runtimeTabId ?? JSON.stringify([threadRef.environmentId, threadRef.threadId, "new"])}
        threadRef={threadRef}
        tabId={tabId}
        tabs={addressTabs}
        history={NO_HISTORY}
        onActivateTab={activateAddressTab}
        url={url}
        loading={loading}
        canGoBack={canGoBack}
        canGoForward={canGoForward}
        refreshDisabled={refreshDisabled}
        focusUrlNonce={focusUrlNonce}
        onBack={handleBack}
        onForward={handleForward}
        onRefresh={handleRefresh}
        onStopLoading={canStopLoading ? handleStopLoading : undefined}
        onSubmit={(next) => void handleSubmitUrl(next)}
        onInvalidInput={(next) => void handleSubmitUrl(next)}
        onCapture={previewBridge && tabId ? handleCapture : undefined}
        captureDisabled={!desktopOverlay || isUnreachable}
        recording={recordingRuntimeTabId !== null}
        trailingActions={ask}
      />
      <div className="relative min-h-0 flex-1 overflow-hidden">
        {runtimeTabId && snapshot && !showEmptyState ? (
          previewBridge ? (
            <BrowserSurfaceSlot
              key={runtimeTabId}
              tabId={runtimeTabId}
              visible={visible}
              className="absolute inset-0 h-full w-full"
            />
          ) : (
            <div className="flex h-full items-center justify-center p-8 text-center">
              <p className="max-w-sm text-sm text-muted-foreground">
                This tab is open in the GOAT desktop app.
              </p>
            </div>
          )
        ) : null}
      </div>
      {visible && !hasAppRootToast ? <ToastProvider /> : null}
    </div>
  );
}
