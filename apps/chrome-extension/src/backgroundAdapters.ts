// Chrome API adapter builders extracted from BridgeController to keep background.ts modular.

import type { BrowserRuntimeCapabilities } from "./browserRuntime.ts";
import { unsupportedDebuggerError } from "./backgroundRoutes.ts";
import type { DebuggerChromeApi } from "./debuggerPolicy.ts";
import type { DownloadsChromeApi } from "./downloads.ts";
import {
  injectableHideForeignExtensionIframes,
  injectableRestoreForeignExtensionIframes,
} from "./extensionOriginBarrier.ts";
import type { TabLifecycleChromeApi } from "./tabLifecycle.ts";
import type { PanelFallbackChromeApi } from "./uiPanelFallback.ts";

const POPUP_FOCUS_WINDOW_MS = 500;

// A browser-created popup takes focus even when its opener is a background debugger target.
// Only undo a switch to the new child of this input, never a switch the person made meanwhile.
async function sendActivation(
  api: ChromeGlobalApi,
  debuggerApi: ChromeDebuggerNamespace,
  opener: number,
  send: () => ReturnType<ChromeDebuggerNamespace["sendCommand"]>,
  stillDriving: () => boolean,
) {
  const { tabs, windows } = api;
  const foreground = async () => {
    const [win, [tab]] = await Promise.all([
      windows.getLastFocused(), tabs.query({ active: true, lastFocusedWindow: true }),
    ]);
    return win.focused && tab?.windowId === win.id ? tab : undefined;
  };
  const started = performance.now();
  let opening: string | undefined;
  const announced: ChromeDebuggerListener = (source, method, params) => {
    if (source.tabId === opener && method === "Page.windowOpen" && params?.["userGesture"] === true && typeof params["url"] === "string") {
      opening = params["url"];
    }
  };
  let child: number | undefined;
  let childWindow: number | undefined;
  let switched = false;
  const activated = ({ tabId }: { tabId: number }) => { if (tabId !== child) switched = true; };
  const focused = (id: number) => { if (id >= 0 && id !== childWindow) switched = true; };
  const created = (tab: chrome.tabs.Tab) => {
    if (opening !== undefined && tab.active && child === undefined) {
      child = tab.id;
      childWindow = tab.windowId;
    }
  };
  // Start the snapshot without introducing a wait between the final page/consent check and dispatch.
  const before = foreground().then((tab) => tab && { id: tab.id, windowId: tab.windowId }, () => undefined);
  debuggerApi.onEvent.addListener(announced);
  tabs.onCreated.addListener(created);
  tabs.onActivated.addListener(activated);
  windows.onFocusChanged.addListener(focused);
  try {
    const result = await send();
    if (child === undefined || switched) return result;
    const previous = await before;
    if (previous?.id === undefined || previous.id === opener) return result;
    // A tab can close or move during dispatch. A lost focus race must not turn a delivered click into a retry.
    try {
      const [current, original] = await Promise.all([foreground(), tabs.get(previous.id)]);
      if (switched || !stillDriving() || performance.now() - started >= POPUP_FOCUS_WINDOW_MS) return result;
      if (current?.id !== child || current.windowId !== childWindow || original.windowId !== previous.windowId) return result;
      // In the same window Chromium can report the selected tab as opener. Require the exact announced destination then.
      const sameWindow = current.windowId === previous.windowId;
      const sameDestination = opening && (current.pendingUrl || current.url) === opening;
      if (current.openerTabId !== opener && !(sameWindow && sameDestination && current.openerTabId === previous.id)) return result;
      if (sameWindow) await tabs.update(previous.id, { active: true });
      else if (original.active) await windows.update?.(current.windowId, { focused: false });
    } catch {
      console.warn("Could not restore browser focus after the page opened a new tab.");
    }
    return result;
  } finally {
    debuggerApi.onEvent.removeListener(announced);
    tabs.onCreated.removeListener(created);
    tabs.onActivated.removeListener(activated);
    windows.onFocusChanged.removeListener(focused);
  }
}

export function buildPanelFallbackApi(resolvedApi: ChromeGlobalApi): PanelFallbackChromeApi {
  return {
    getWindow: (windowId) => resolvedApi.windows.get(windowId).catch(() => null),
    createWindow: (createData) => {
      if (typeof resolvedApi.windows.create !== "function") {
        return Promise.reject(new Error("windows.create API unavailable."));
      }
      return resolvedApi.windows.create(createData);
    },
    updateWindow: (windowId, updateInfo) => {
      if (typeof resolvedApi.windows.update !== "function") {
        return Promise.reject(new Error("windows.update API unavailable."));
      }
      return resolvedApi.windows.update(windowId, updateInfo);
    },
    ...(typeof resolvedApi.sidePanel?.open === "function"
      ? {
          openSidePanel: (opts: { readonly windowId: number }) =>
            resolvedApi.sidePanel?.open?.(opts) ?? Promise.resolve(),
        }
      : {}),
    getPopupUrl: () => {
      const popupPath = resolvedApi.runtime.getManifest().action?.default_popup ?? "popup.html";
      return typeof resolvedApi.runtime.getURL === "function"
        ? resolvedApi.runtime.getURL(popupPath)
        : `chrome-extension://${resolvedApi.runtime.id}/${popupPath}`;
    },
  };
}

export function buildDebuggerApi(
  resolvedApi: ChromeGlobalApi,
  isAllowedFileSchemeAccess: () => Promise<boolean>,
  isDrivenTab: (tabId: number) => boolean,
  isPaused: (tabId: number) => boolean,
): DebuggerChromeApi {
  const scriptingApi = resolvedApi.scripting;
  return {
    attach: (target, version) => {
      if (!resolvedApi.debugger) {
        return Promise.reject(unsupportedDebuggerError("attach_tab"));
      }
      return resolvedApi.debugger.attach(target, version);
    },
    detach: (target) => {
      if (!resolvedApi.debugger) return Promise.resolve();
      return resolvedApi.debugger.detach(target);
    },
    sendCommand: (target, method, params) => {
      const debuggerApi = resolvedApi.debugger;
      if (!debuggerApi) {
        return Promise.reject(unsupportedDebuggerError(method));
      }
      const send = () => debuggerApi.sendCommand(target, method, params);
      const opener = target.tabId;
      const type = params?.["type"];
      const activation = (method === "Input.dispatchMouseEvent" && (type === "mousePressed" || type === "mouseReleased"))
        || (method === "Input.dispatchKeyEvent" && (type === "keyDown" || type === "rawKeyDown" || type === "keyUp"));
      if (!activation || opener === undefined) return send();
      return sendActivation(resolvedApi, debuggerApi, opener, send, () => isDrivenTab(opener) && !isPaused(opener));
    },
    getTargets: () => {
      if (!resolvedApi.debugger) return Promise.resolve([]);
      return resolvedApi.debugger.getTargets();
    },
    getTab: (tabId) => resolvedApi.tabs.get(tabId).catch(() => null),
    getWindow: (windowId) => resolvedApi.windows.get(windowId).catch(() => null),
    isAllowedFileSchemeAccess,
    getExtensionId: () => resolvedApi.runtime.id,
    isDrivenTab,
    ...(scriptingApi
      ? {
          mitigateForeignExtensionIframes: async (tabId: number): Promise<number> => {
            const results = await scriptingApi
              .executeScript({
                target: { tabId, allFrames: false },
                func: injectableHideForeignExtensionIframes,
                args: [resolvedApi.runtime.id],
              })
              .catch(() => []);
            const first = results[0]?.result;
            return typeof first === "number" ? first : 0;
          },
          restoreForeignExtensionIframes: async (tabId: number): Promise<void> => {
            await scriptingApi
              .executeScript({
                target: { tabId, allFrames: false },
                func: injectableRestoreForeignExtensionIframes,
              })
              .catch(() => {});
          },
        }
      : {}),
  };
}

export function buildTabLifecycleApi(
  resolvedApi: ChromeGlobalApi,
  isAllowedFileSchemeAccess: () => Promise<boolean>,
): TabLifecycleChromeApi {
  return {
    getTab: (tabId) => resolvedApi.tabs.get(tabId).catch(() => null),
    queryTabs: (query) => resolvedApi.tabs.query(query),
    createTab: (props) => resolvedApi.tabs.create(props),
    removeTab: (tabId) => resolvedApi.tabs.remove(tabId),
    discardTab: (tabId) => resolvedApi.tabs.discard(tabId),
    groupTabs: (options) => {
      try {
        return typeof resolvedApi.tabs.group === "function"
          ? resolvedApi.tabs.group(options)
          : Promise.reject(new Error("tabGroups API unavailable in this browser"));
      } catch (err) {
        return Promise.reject(err);
      }
    },
    ungroupTab: (tabId) => {
      try {
        return typeof resolvedApi.tabs.ungroup === "function"
          ? resolvedApi.tabs.ungroup(tabId)
          : Promise.resolve();
      } catch {
        return Promise.resolve();
      }
    },
    updateTabGroup: (groupId, props) => {
      const tg = resolvedApi.tabGroups;
      return tg
        ? tg.update(groupId, props)
        : Promise.reject(new Error("tabGroups API unavailable in this browser"));
    },
    queryTabGroups: (query) => {
      const tg = resolvedApi.tabGroups;
      return tg ? tg.query(query) : Promise.resolve([]);
    },
    getWindow: (windowId) => resolvedApi.windows.get(windowId).catch(() => null),
    isAllowedFileSchemeAccess,
  };
}

export function buildDownloadsApi(
  resolvedApi: ChromeGlobalApi,
  capabilities: BrowserRuntimeCapabilities,
): DownloadsChromeApi {
  return {
    hasDownloadsPermission: async () => {
      if (!capabilities.supportsOptionalDownloads) return false;
      const granted = await resolvedApi.permissions
        .contains({ permissions: ["downloads"] })
        .catch(() => false);
      return (
        granted &&
        typeof resolvedApi.downloads?.onDeterminingFilename?.addListener === "function"
      );
    },
    hasNotificationsPermission: () =>
      capabilities.supportsOptionalNotifications
        ? resolvedApi.permissions.contains({ permissions: ["notifications"] }).catch(() => false)
        : Promise.resolve(false),
    cancelDownload: (downloadId) =>
      resolvedApi.downloads ? resolvedApi.downloads.cancel(downloadId) : Promise.resolve(),
    addDeterminingFilenameListener: (fn) => {
      resolvedApi.downloads?.onDeterminingFilename?.addListener(fn);
    },
    removeDeterminingFilenameListener: (fn) => {
      resolvedApi.downloads?.onDeterminingFilename?.removeListener(fn);
    },
    addChangedListener: (fn) => {
      resolvedApi.downloads?.onChanged.addListener(fn);
    },
    removeChangedListener: (fn) => {
      resolvedApi.downloads?.onChanged.removeListener(fn);
    },
    addCreatedListener: (fn) => {
      resolvedApi.downloads?.onCreated?.addListener(fn);
    },
    removeCreatedListener: (fn) => {
      resolvedApi.downloads?.onCreated?.removeListener(fn);
    },
    notifyBlocked: (title, message) => {
      try {
        resolvedApi.notifications?.create(`goat-dl-block-${Date.now()}`, {
          type: "basic",
          iconUrl: "icons/icon-128.png",
          title,
          message,
        });
      } catch {
        // Notifications API may be absent if permission was revoked.
      }
    },
  };
}
