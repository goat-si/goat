import { FIRST_PAINT_CHANNEL, REQUEST_PAINT_CHANNEL } from "./GuestProtocol.ts";
import type { PreviewPort } from "./previewPort.ts";

const SLOW_LOAD_MS = 10_000;
let nextPaintRequest = 0;

// Installed at did-attach-webview, before the renderer registers the guest. Each navigation gets
// a new challenge; a queued IPC reply from an earlier document cannot satisfy the new one.
export const watchFirstPaint = (wc: Electron.WebContents, port: PreviewPort) => {
  let started = false;
  let committed = false;
  let painted = false;
  let slow = false;
  let timer: unknown;
  let request = 0;
  let listener: ((slow: boolean) => void) | undefined;
  const clearTimer = () => {
    if (timer !== undefined) port.clearTimeout(timer);
    timer = undefined;
  };
  const publish = (value: boolean) => {
    slow = value;
    listener?.(value);
  };
  const start = () => {
    clearTimer();
    started = true;
    request = ++nextPaintRequest;
    committed = false;
    painted = false;
    publish(false);
    timer = port.setTimeout(() => { timer = undefined; if (!painted) publish(true); }, SLOW_LOAD_MS);
  };
  const onNavigation = (event: Electron.Event<Electron.WebContentsDidStartNavigationEventParams>) => {
    if (event.isMainFrame && !event.isSameDocument) start();
  };
  const onCommit = (_event: Electron.Event, url: string) => {
    // The initial empty document is not the requested page, even if it paints.
    committed = Boolean(url) && url !== "about:blank";
    requestPaint();
  };
  const onPaint = (event: Electron.IpcMainEvent, raw: unknown) => {
    if (event.senderFrame !== wc.mainFrame || !raw || typeof raw !== "object") return;
    const data = raw as { name?: unknown; request?: unknown };
    if ((data.name !== "first-paint" && data.name !== "first-contentful-paint") ||
        !committed || !started || data.request !== request) return;
    painted = true;
    clearTimer();
    publish(false);
  };
  const cancel = () => {
    clearTimer();
    started = false;
    committed = false;
    request = ++nextPaintRequest;
    publish(false);
  };
  const onFailure = (_event: Electron.Event, code: number, _description: string, _url: string, isMainFrame: boolean) => {
    if (isMainFrame && code !== -3) cancel();
  };
  const onProvisionalFailure = (_event: Electron.Event, _code: number, _description: string, _url: string, isMainFrame: boolean) => {
    // An aborted navigation can be superseded by another main-frame load. Its stop event,
    // or a failure when no main-frame load remains, ends the current watch.
    if (isMainFrame && !wc.isLoadingMainFrame()) cancel();
  };
  const onFrameFinished = (_event: Electron.Event, isMainFrame: boolean) => {
    if (isMainFrame) cancel();
  };
  const onStopped = () => { if (!wc.isLoadingMainFrame()) cancel(); };
  const requestPaint = () => {
    if (!committed || wc.isDestroyed()) return;
    try { wc.send(REQUEST_PAINT_CHANNEL, request); } catch { /* The preload may not exist until dom-ready. */ }
  };
  wc.on("did-start-navigation", onNavigation);
  wc.on("did-navigate", onCommit);
  wc.on("did-fail-load", onFailure);
  wc.on("did-fail-provisional-load", onProvisionalFailure);
  wc.on("did-frame-finish-load", onFrameFinished);
  wc.on("did-stop-loading", onStopped);
  wc.on("render-process-gone", cancel);
  wc.on("dom-ready", requestPaint);
  wc.ipc.on(FIRST_PAINT_CHANNEL, onPaint);
  if (wc.isLoadingMainFrame()) {
    start();
    // Attachment can lag the main-frame commit. Query the committed document's buffered entry.
    committed = Boolean(wc.getURL()) && wc.getURL() !== "about:blank";
  }
  requestPaint();
  return {
    startIfNeeded() { if (!started) start(); },
    cancel,
    subscribe(next: (slow: boolean) => void) { listener = next; next(slow); requestPaint(); },
    dispose() {
      listener = undefined;
      clearTimer();
      wc.off("did-start-navigation", onNavigation);
      wc.off("did-navigate", onCommit);
      wc.off("did-fail-load", onFailure);
      wc.off("did-fail-provisional-load", onProvisionalFailure);
      wc.off("did-frame-finish-load", onFrameFinished);
      wc.off("did-stop-loading", onStopped);
      wc.off("render-process-gone", cancel);
      wc.off("dom-ready", requestPaint);
      wc.ipc.off(FIRST_PAINT_CHANNEL, onPaint);
    },
  };
};
