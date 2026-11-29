// Seam (P3-B slice 1): replaces v1 apps/web/src/components/preview/previewBridge.ts @916b5ccc1b2 (28 lines).
// v1 reads window.desktopBridge.preview (Electron preload) and wraps captureScreenshot / recording.startScreencast to
// decode capture failures that contextBridge strips from rejected Errors. GOAT 2's shell never sets window.desktopBridge
// (seam/goat2/globals.d.ts); its main-window preload exposes window.goat2Desktop.preview instead (apps/desktop/src/
// preload.cts, trusted app page only) with v1 DesktopPreviewBridge's names and shapes for the slice-1 subset below.
// Capture and recording come in slice 2 (plan Revision A1 P1-3), so there is nothing to decode yet; when they land,
// v1's unwrapPreviewCaptureResult comes back here unchanged. Everything else is v1's logic: null outside the desktop
// app, the native object spread otherwise. docs/PROVENANCE.md bridge table.
import type { DesktopPreviewBridge, DesktopPreviewWebviewConfig } from "@goat/contracts";

/** What GOAT 2's preload exposes (shared contract with apps/desktop, lane P3-B). */
export type Goat2PreviewBridge = Pick<
  DesktopPreviewBridge,
  | "setForwardedShortcuts"
  | "createTab"
  | "closeTab"
  | "registerWebview"
  | "navigate"
  | "goBack"
  | "goForward"
  | "refresh"
  | "stopLoading"
  | "zoomIn"
  | "zoomOut"
  | "resetZoom"
  | "setZoomFactor"
  | "hardReload"
  | "setAudioMuted"
  | "openDevTools"
  | "onStateChange"
  | "onOpenLink"
> & {
  /** v1 DesktopPreviewWebviewConfig without preloadUrl: the desktop forces the guest preload in will-attach-webview. */
  readonly getPreviewConfig: (
    ...args: Parameters<DesktopPreviewBridge["getPreviewConfig"]>
  ) => Promise<Omit<DesktopPreviewWebviewConfig, "preloadUrl"> & { readonly preloadUrl?: string | null }>;
};

/** The bridge the lifted v1 files call: the preload's subset plus v1 members slice 1 answers here (see each). */
export type PreviewBridge = Goat2PreviewBridge &
  Pick<DesktopPreviewBridge, "setShown" | "setCaptureDrawn">;

export function readGoat2PreviewBridge(): Goat2PreviewBridge | null {
  if (typeof window === "undefined") return null;
  return (window as { goat2Desktop?: { preview?: Goat2PreviewBridge } }).goat2Desktop?.preview ?? null;
}

const nativePreviewBridge = readGoat2PreviewBridge();

export const previewBridge: PreviewBridge | null = nativePreviewBridge
  ? {
      ...nativePreviewBridge,
      // v1 setShown "tells the tab's server whether its webview is on screen" (contracts ipc.ts:1276); v1's desktop
      // forwards it only for server-driven tabs (TabVisibility.ts). GOAT 2 has no server-driven tabs until the
      // browser-helper relay (slice 2), so there is no one to tell; HostedBrowserWebview still calls it after register.
      setShown: async () => undefined,
      // setCaptureDrawn stays absent, as in v1 desktop builds without it: HostedBrowserWebview then registers without
      // capture-draw reports (registerWebview's third argument false).
    }
  : null;
