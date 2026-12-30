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
      if (!resolvedApi.debugger) {
        return Promise.reject(unsupportedDebuggerError(method));
      }
      return resolvedApi.debugger.sendCommand(target, method, params);
    },
    getTargets: () => {
      if (!resolvedApi.debugger) return Promise.resolve([]);
      return resolvedApi.debugger.getTargets();
    },
    getTab: (tabId) => resolvedApi.tabs.get(tabId).catch(() => null),
    ...(typeof resolvedApi.tabs.update === "function"
      ? {
          updateTab: (tabId: number, props: { readonly active?: boolean }) =>
            resolvedApi.tabs.update?.(tabId, props) ?? Promise.resolve(undefined),
        }
      : {}),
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
