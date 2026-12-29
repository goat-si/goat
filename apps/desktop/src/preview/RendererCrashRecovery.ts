// Electron retains WebContents after a crash, but its debugger hangs and agent references are stale.
// Restore control on restart. Keep the failure until a document commits because a 204 leaves an empty renderer.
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
  readonly onGone: (webContentsId: number, failure: PreviewAutomationLoadError) => void;
}) => {
  const { port, store, control } = deps;
  const watched = new WeakSet<Electron.WebContents>();
  const failures = new WeakMap<Electron.WebContents, PreviewAutomationLoadError>();

  const watch = (wc: Electron.WebContents): void => {
    if (watched.has(wc)) return;
    watched.add(wc);
    const webContentsId = wc.id;
    let dead = false;
    const onAlive = (): void => {
      if (!dead) return;
      dead = false;
      control.rendererBack(webContentsId);
      const tabId = store.tabIdForWebContents(webContentsId);
      if (tabId !== null) void control.restoreControlSession(tabId, wc);
      else void control.ensureControlSession(wc).catch(() => undefined);
    };
    const onBack = (): void => {
      failures.delete(wc);
      for (const [event, listener] of recovery) wc.off(event as never, listener as never);
      onAlive();
    };
    const onStopped = (): void => {
      if (!wc.isDestroyed() && !wc.isCrashed()) onAlive();
    };
    // An error page is a document too; after ERR_ABORTED (-3) nothing was loaded.
    const onFailed = (_event: Electron.Event, code: number, _description: string, _url: string, isMainFrame: boolean): void => {
      if (isMainFrame && code !== -3) onBack();
    };
    const recovery = [["did-navigate", onBack], ["did-fail-load", onFailed], ["did-stop-loading", onStopped]] as const;
    wc.on("render-process-gone", (_event, details) => {
      if (wc.isDestroyed()) return;
      const reason = details?.reason;
      port.log(`Preview renderer process gone. webContentsId=${webContentsId} reason=${reason ?? "unknown"}`);
      control.rendererGone(wc);
      dead = true;
      if (!failures.has(wc)) for (const [event, listener] of recovery) wc.on(event as never, listener as never);
      const tabId = store.tabIdForWebContents(webContentsId);
      const tab = tabId === null ? undefined : store.get().get(tabId);
      const status = tab?.navStatus;
      const url = status === undefined || status.kind === "Idle" ? stripPreviewUrlUserinfo(wc.getURL()) : status.url;
      const failure = { url, code: RENDERER_GONE_CODE, description: describe(reason) };
      failures.set(wc, failure);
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
  return {
    watch,
    failureOf: (wc: Electron.WebContents): PreviewAutomationLoadError | undefined => failures.get(wc),
  };
};
