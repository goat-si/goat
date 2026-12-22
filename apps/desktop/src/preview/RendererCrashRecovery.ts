// A guest whose renderer process died (crash, out of memory, killed). Electron keeps the WebContents, its URL and its
// history, so without this the tab went on claiming the page was loaded while every debugger command hung.
// - Gone: the dead debugger session is dropped at once (ControlSession.rendererGone) and the tab shows a failed load
//   with RENDERER_GONE_CODE; AutomationPorts.ts reads that as a new page surface, so agent refs from before the crash
//   are stale.
// - Back: a main-frame load that reaches a document again (reload, navigate, history) has a live renderer; the control
//   session is restored then, never while the renderer is dead (its commands would not answer).
import type { ControlSessions } from "./ControlSession.ts";
import type { DesktopPreviewNavStatus, PreviewAutomationLoadError } from "./previewContracts.ts";
import type { PreviewPort } from "./previewPort.ts";
import { stripPreviewUrlUserinfo } from "./previewUrl.ts";
import type { TabStore } from "./TabLife.ts";

/** navStatus.code of a tab whose renderer is gone; outside Chromium's network error codes (-1 to -999). */
export const RENDERER_GONE_CODE = -1000;

export const isRendererGone = (status: DesktopPreviewNavStatus): boolean =>
  status.kind === "LoadFailed" && status.code === RENDERER_GONE_CODE;

const describe = (reason: string | undefined): string =>
  reason === "oom" || reason === "memory-eviction" ? "ERR_RENDERER_OUT_OF_MEMORY" : "ERR_RENDERER_CRASHED";

export const createRendererCrashRecovery = (deps: {
  readonly port: PreviewPort;
  readonly store: TabStore;
  readonly control: Pick<ControlSessions, "rendererGone" | "rendererBack" | "restoreControlSession" | "ensureControlSession">;
  /** The failure of a guest that may not be registered with a tab yet. */
  readonly onGone: (webContentsId: number, failure: PreviewAutomationLoadError) => void;
}) => {
  const { port, store, control } = deps;
  const watched = new WeakSet<Electron.WebContents>();

  /** Watches a guest for the rest of its life. Repeating it is harmless. */
  const watch = (wc: Electron.WebContents): void => {
    if (watched.has(wc)) return;
    watched.add(wc);
    const webContentsId = wc.id;
    let gone = false;
    const onBack = (): void => {
      if (!gone) return;
      gone = false;
      wc.off("did-navigate", onBack);
      wc.off("did-fail-load", onFailed);
      control.rendererBack(webContentsId);
      const tabId = store.tabIdForWebContents(webContentsId);
      // A popup or a guest without a tab yet gets its session as prepareWebview gave it one.
      if (tabId !== null) void control.restoreControlSession(tabId, wc);
      else void control.ensureControlSession(wc).catch(() => undefined);
    };
    // An error page runs in a renderer too; ERR_ABORTED (-3) leaves the dead one in place.
    const onFailed = (_event: Electron.Event, code: number, _description: string, _url: string, isMainFrame: boolean): void => {
      if (isMainFrame && code !== -3) onBack();
    };
    wc.on("render-process-gone", (_event, details) => {
      if (wc.isDestroyed()) return;
      const reason = details?.reason;
      port.log(`Preview renderer process gone. webContentsId=${webContentsId} reason=${reason ?? "unknown"}`);
      control.rendererGone(wc);
      if (!gone) {
        gone = true;
        wc.on("did-navigate", onBack);
        wc.on("did-fail-load", onFailed);
      }
      const tabId = store.tabIdForWebContents(webContentsId);
      const tab = tabId === null ? undefined : store.get().get(tabId);
      const status = tab?.navStatus;
      const url = status === undefined || status.kind === "Idle" ? stripPreviewUrlUserinfo(wc.getURL()) : status.url;
      const failure = { url, code: RENDERER_GONE_CODE, description: describe(reason) };
      deps.onGone(webContentsId, failure);
      if (tabId === null || tab === undefined) return;
      store.update(tabId, {
        navStatus: { kind: "LoadFailed", title: status === undefined || status.kind === "Idle" ? "" : status.title, ...failure },
        audible: false,
        unresponsive: false,
        slowLoading: false,
      });
    });
  };
  return { watch };
};
