// Managed popup helpers for TabLife.ts (kept separate to keep TabLife.ts within the 1000-line budget).
import { createRequire } from "node:module";
import type { ControlSessions } from "./ControlSession.ts";
import { loadUrlAllowingRedirects } from "./loadUrlAllowingRedirects.ts";
import { attempt, attemptPromise, PreviewTabNotFoundError } from "./ManagerErrors.ts";
import type { ManagedPopupHost, ManagedPopupTabRecord, ManagedPopupWindowOptions } from "./PopupLifecycle.ts";
import { deadlineClock, DispatchExpiredError } from "./automation/AutomationPort.ts";

/** Opens a managed popup's window; undefined outside Electron. */
export function managedPopupWindowFactory(): ((windowOptions: ManagedPopupWindowOptions) => ManagedPopupHost) | undefined {
  if (typeof process.versions?.electron !== "string") return undefined;
  return (windowOptions) => {
    const { BrowserWindow } = createRequire(import.meta.url)("electron") as { readonly BrowserWindow: new (opts?: Electron.BrowserWindowConstructorOptions) => Electron.BrowserWindow };
    return new BrowserWindow(windowOptions);
  };
}

export function isManagedPopupTabId(tabId: string): boolean {
  return tabId.includes(":popup:");
}

export async function navigateManagedPopup(input: {
  readonly tabId: string;
  readonly url: string;
  readonly popup: ManagedPopupTabRecord | undefined;
  readonly control: Pick<ControlSessions, "leaveBusyPage">;
  readonly deadlineAt?: number | undefined;
  readonly expired: (deadlineAt: number | undefined) => boolean;
}): Promise<void> {
  const { tabId, url, popup, control, deadlineAt, expired } = input;
  const popupWc = popup?.webContents;
  if (!popupWc || popupWc.isDestroyed()) throw new PreviewTabNotFoundError({ tabId });
  await control.leaveBusyPage(popupWc, deadlineAt);
  if (expired(deadlineAt)) throw new DispatchExpiredError();
  if (popupWc.isDestroyed()) throw new PreviewTabNotFoundError({ tabId });
  if (popupWc.getURL() === url) {
    attempt({ operation: "navigate.reload", tabId, webContentsId: popupWc.id }, () => popupWc.reload());
    return;
  }
  await attemptPromise({ operation: "navigate.loadURL", tabId, webContentsId: popupWc.id }, () =>
    loadUrlAllowingRedirects(popupWc, url, deadlineAt, deadlineClock),
  );
}

/** Tells the agent, in the source page's recent alerts, why its new tab or popup did not open. */
export function noticePopupLimit(
  webContentsIdOf: (tabId: string) => number | null,
  dialogs: { recordNotice(webContentsId: number, message: string): void },
  log: (line: string) => void,
): (sourceTabId: string, limit: string) => void {
  // One line per page and limit: a page that keeps opening windows cannot fill the log.
  const logged = new Set<string>();
  return (sourceTabId, limit) => {
    const key = sourceTabId + "|" + limit;
    if (!logged.has(key) && logged.size < 64) log(`Refused an agent popup. sourceTabId=${sourceTabId} limit=${limit}`);
    if (logged.size < 64) logged.add(key);
    const id = webContentsIdOf(sourceTabId);
    if (id !== null) dialogs.recordNotice(id, `[GOAT] The page's new tab or popup was not opened: ${limit}. Close one, then try again.`);
  };
}

export function composePopupAttachCleanup(
  disposeDialogs: () => void,
  control: Pick<ControlSessions, "detachControlSession">,
  popupWcId: number,
  detachInput?: () => void,
): () => void {
  return () => {
    try {
      disposeDialogs();
    } finally {
      try {
        detachInput?.();
      } finally {
        void Promise.resolve(control.detachControlSession(popupWcId)).catch(() => undefined);
      }
    }
  };
}

export function resolveLiveTabOrPopupWebContents(
  tabId: string,
  storeTab: { readonly webContentsId: number | null } | undefined,
  fromId: (id: number) => Electron.WebContents | null | undefined,
  getPopup: (id: string) => ManagedPopupTabRecord | undefined,
): Electron.WebContents | null {
  const wc = storeTab
    ? storeTab.webContentsId != null
      ? fromId(storeTab.webContentsId)
      : null
    : getPopup(tabId)?.webContents;
  return wc && !wc.isDestroyed() ? wc : null;
}

export function adoptManagedPopupTab(
  popupTabId: string,
  popupRegistry: {
    getPopup(id: string): ManagedPopupTabRecord | undefined;
    updatePopup?: (id: string, patch: { readonly adopted?: boolean }) => void;
  },
  popupLifecycles: ReadonlyMap<string, { adoptPopup(id: string): boolean }>,
): boolean {
  const popup = popupRegistry.getPopup(popupTabId);
  if (!popup) return false;
  const lifecycle = popup.openerTabId ? popupLifecycles.get(popup.openerTabId) : undefined;
  return lifecycle ? lifecycle.adoptPopup(popupTabId) : (popupRegistry.updatePopup?.(popupTabId, { adopted: true }), true);
}
