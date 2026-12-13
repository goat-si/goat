// Cross-browser WebExtension runtime adapter & capability detection.
// Resolves `globalThis.browser ?? globalThis.chrome` and guards optional browser namespaces
// (debugger, tabGroups, downloads, storage.session, webRequest, webNavigation, onUpdateAvailable,
// isAllowedFileSchemeAccess) so the shared bundle runs cleanly on Chromium, Firefox 128+, and Safari.

export interface BrowserRuntimeCapabilities {
  readonly hasDebugger: boolean;
  readonly hasTabGroups: boolean;
  readonly hasWebRequest: boolean;
  readonly hasWebNavigation: boolean;
  readonly hasDownloads: boolean;
  readonly hasNotifications: boolean;
  readonly hasStorageSession: boolean;
  readonly hasAllowedFileSchemeAccess: boolean;
  readonly hasRuntimeOnUpdateAvailable: boolean;
}

export function getBrowserApi(): ChromeGlobalApi | null {
  const g = globalThis as unknown as {
    readonly browser?: ChromeGlobalApi;
    readonly chrome?: ChromeGlobalApi;
  };
  if (g.browser && typeof g.browser.runtime === "object" && g.browser.runtime !== null) {
    return g.browser;
  }
  if (g.chrome && typeof g.chrome.runtime === "object" && g.chrome.runtime !== null) {
    return g.chrome;
  }
  return null;
}

export function detectRuntimeCapabilities(
  api: ChromeGlobalApi | null = getBrowserApi(),
): BrowserRuntimeCapabilities {
  if (!api) {
    return {
      hasDebugger: false,
      hasTabGroups: false,
      hasWebRequest: false,
      hasWebNavigation: false,
      hasDownloads: false,
      hasNotifications: false,
      hasStorageSession: false,
      hasAllowedFileSchemeAccess: false,
      hasRuntimeOnUpdateAvailable: false,
    };
  }
  const hasDebugger =
    typeof api.debugger === "object" &&
    api.debugger !== null &&
    typeof api.debugger.attach === "function" &&
    typeof api.debugger.sendCommand === "function";
  const hasTabGroups =
    typeof api.tabGroups === "object" &&
    api.tabGroups !== null &&
    typeof api.tabGroups.update === "function" &&
    typeof api.tabs?.group === "function" &&
    typeof api.tabs?.ungroup === "function";
  const hasWebRequest =
    typeof api.webRequest === "object" &&
    api.webRequest !== null &&
    typeof api.webRequest.onBeforeRequest?.addListener === "function";
  const hasWebNavigation =
    typeof api.webNavigation === "object" &&
    api.webNavigation !== null &&
    typeof api.webNavigation.onBeforeNavigate?.addListener === "function";
  const hasDownloads =
    typeof api.downloads === "object" &&
    api.downloads !== null &&
    typeof api.downloads.cancel === "function" &&
    typeof api.downloads.onDeterminingFilename?.addListener === "function";
  const hasNotifications =
    typeof api.notifications === "object" &&
    api.notifications !== null &&
    typeof api.notifications.create === "function";
  const hasStorageSession =
    typeof api.storage?.session === "object" &&
    api.storage.session !== null &&
    typeof api.storage.session.get === "function" &&
    typeof api.storage.session.set === "function";
  const hasAllowedFileSchemeAccess =
    typeof api.extension === "object" &&
    api.extension !== null &&
    typeof api.extension.isAllowedFileSchemeAccess === "function";
  const hasRuntimeOnUpdateAvailable =
    typeof api.runtime?.onUpdateAvailable?.addListener === "function";

  return {
    hasDebugger,
    hasTabGroups,
    hasWebRequest,
    hasWebNavigation,
    hasDownloads,
    hasNotifications,
    hasStorageSession,
    hasAllowedFileSchemeAccess,
    hasRuntimeOnUpdateAvailable,
  };
}

export function computeAdvertisedCapabilities(
  caps: BrowserRuntimeCapabilities,
): readonly string[] {
  const advertised: string[] = ["dns_rebinding_guard"];
  if (caps.hasDebugger) {
    advertised.push("cdp_flat_session_125", "human_yield_overlay");
  }
  if (caps.hasTabGroups) {
    advertised.push("tab_groups");
  }
  if (caps.hasDownloads) {
    advertised.push("dynamic_downloads");
  }
  if (caps.hasWebRequest) {
    advertised.push("web_request_guard");
  }
  if (caps.hasWebNavigation) {
    advertised.push("web_navigation_guard");
  }
  return advertised;
}
