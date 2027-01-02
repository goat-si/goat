/**
 * Popup adoption and window-open navigation policy for embedded preview tabs.
 *
 * MIT License
 * Copyright (c) 2026 T3 Tools Inc.
 * Copyright (c) 2026 Emanuele Di Pietro
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */

import { attachAgentEgressGuard, checkAgentPopupOpenUrl, type AgentEgressOptions } from "./automation/egressGuard.ts";

const MAX_LIVE_POPUPS = 4;
/** An agent tab's target="_blank" links open here too, hidden, where a person's open workspace tabs. */
const MAX_LIVE_AGENT_POPUPS = 12;
const MAX_POPUP_DEPTH = 4;
const MAX_POPUPS_PER_DOCUMENT = 16;

const POPUP_WINDOW_GEOMETRY_FEATURE_NAMES: ReadonlySet<string> = new Set([
  "width",
  "height",
  "innerwidth",
  "innerheight",
  "outerwidth",
  "outerheight",
  "left",
  "top",
  "screenx",
  "screeny",
]);

const POPUP_WINDOW_UI_FEATURE_NAMES: ReadonlySet<string> = new Set([
  "location",
  "menubar",
  "resizable",
  "scrollbars",
  "status",
  "toolbar",
]);

const NON_POPUP_WINDOW_FEATURE_NAMES: ReadonlySet<string> = new Set([
  "noopener",
  "noreferrer",
  "attributionsrc",
]);

// Electron can also report a javascript: window.open as about:blank. It is
// indistinguishable here from a blank child the same-origin opener can script.
export const isBlankPopupUrl = (url: string) => url === "" || url === "about:blank";

export const popupWebOrigin = (url: string): string | undefined => {
  try {
    const parsed = new URL(url);
    if (
      (parsed.protocol === "http:" || parsed.protocol === "https:") &&
      !parsed.username &&
      !parsed.password
    ) {
      return parsed.origin;
    }
  } catch {
  }
  return undefined;
};

function isEnabledWindowFeature(value: string): boolean {
  return value !== "0" && value !== "false" && value !== "no";
}

function getBrowserWindowFeatureIntent(features: string): {
  readonly requestsPopup: boolean;
  readonly disownsOpener: boolean;
} {
  let requestsPopup = false;
  let disownsOpener = false;
  let hasPopupRelevantFeature = false;
  const enabledUiFeatures = new Map<string, boolean>();

  for (const rawFeature of features.split(",")) {
    const separatorIndex = rawFeature.indexOf("=");
    const name = rawFeature
      .slice(0, separatorIndex === -1 ? undefined : separatorIndex)
      .trim()
      .toLowerCase();
    const value =
      separatorIndex === -1
        ? ""
        : rawFeature
            .slice(separatorIndex + 1)
            .trim()
            .toLowerCase();

    if (POPUP_WINDOW_GEOMETRY_FEATURE_NAMES.has(name)) {
      requestsPopup = true;
    }
    if (POPUP_WINDOW_UI_FEATURE_NAMES.has(name)) {
      hasPopupRelevantFeature = true;
      enabledUiFeatures.set(name, isEnabledWindowFeature(value));
    } else if (name.length > 0 && !NON_POPUP_WINDOW_FEATURE_NAMES.has(name)) {
      hasPopupRelevantFeature = true;
    }
    if (name === "popup" && isEnabledWindowFeature(value)) {
      requestsPopup = true;
    }
    if ((name === "noopener" || name === "noreferrer") && isEnabledWindowFeature(value)) {
      disownsOpener = true;
    }
  }

  if (!requestsPopup && hasPopupRelevantFeature) {
    const isUiFeatureEnabled = (name: string): boolean => enabledUiFeatures.get(name) ?? false;
    requestsPopup =
      (!isUiFeatureEnabled("location") && !isUiFeatureEnabled("toolbar")) ||
      !isUiFeatureEnabled("menubar") ||
      !isUiFeatureEnabled("resizable") ||
      !isUiFeatureEnabled("scrollbars") ||
      !isUiFeatureEnabled("status");
  }

  return { requestsPopup, disownsOpener };
}

export type BrowserWindowOpenDecision =
  | { readonly kind: "deny" }
  | { readonly kind: "popup" }
  | { readonly kind: "workspace-tab"; readonly url: string };

export function decideBrowserWindowOpenRequest(input: {
  readonly url: string;
  readonly disposition: Electron.HandlerDetails["disposition"];
  readonly frameName?: string;
  readonly features?: string;
  readonly hasPostBody?: boolean;
}): BrowserWindowOpenDecision {
  if (isBlankPopupUrl(input.url)) {
    return { kind: "popup" };
  }
  if (!popupWebOrigin(input.url)) {
    return { kind: "deny" };
  }

  const featureIntent = getBrowserWindowFeatureIntent(input.features ?? "");
  const frameName = input.frameName ?? "";
  const hasNamedWindowTarget = frameName.length > 0 && frameName !== "_blank";
  const isScriptPopup =
    input.disposition === "new-window" &&
    (featureIntent.requestsPopup || (hasNamedWindowTarget && !featureIntent.disownsOpener));

  if (isScriptPopup || input.hasPostBody === true) {
    return { kind: "popup" };
  }

  return { kind: "workspace-tab", url: input.url };
}

export interface ManagedPopupHost {
  readonly webContents: Electron.WebContents;
  readonly show?: () => void;
  readonly destroy: () => void;
  readonly isDestroyed: () => boolean;
  readonly once?: (event: "closed", listener: () => void) => void;
  readonly off?: (event: "closed", listener: () => void) => void;
}

export interface ManagedPopupTabRecord {
  readonly tabId: string;
  readonly openerTabId: string;
  readonly webContents: Electron.WebContents;
  readonly url: string;
  readonly openerOrigin: string | undefined;
  readonly hidden: boolean;
  readonly openedHidden?: boolean;
  readonly sourceWebContentsId?: number;
  readonly adopted: boolean;
  /** Whether somebody is asked before it closes. An agent that drives it leaves it. */
  readonly asksPerson?: () => boolean;
  readonly reveal: () => void;
  readonly close: () => void;
}

export interface ManagedPopupRegistry {
  registerPopup(record: ManagedPopupTabRecord): void;
  unregisterPopup(tabId: string): void;
  listPopups(openerTabId?: string): ReadonlyArray<ManagedPopupTabRecord>;
  getPopup(tabId: string): ManagedPopupTabRecord | undefined;
  updatePopup?(tabId: string, patch: Partial<Pick<ManagedPopupTabRecord, "hidden" | "adopted" | "url">>): void;
}

export function createManagedPopupRegistry(options?: {
  readonly onRegister?: (record: ManagedPopupTabRecord) => void;
  readonly onUnregister?: (tabId: string) => void;
}): ManagedPopupRegistry {
  const entries = new Map<string, ManagedPopupTabRecord>();
  return {
    registerPopup(record) {
      entries.set(record.tabId, record);
      options?.onRegister?.(record);
    },
    unregisterPopup(tabId) {
      entries.delete(tabId);
      options?.onUnregister?.(tabId);
    },
    listPopups(openerTabId) {
      const all = [...entries.values()];
      return openerTabId === undefined ? all : all.filter((entry) => entry.openerTabId === openerTabId);
    },
    getPopup: (tabId) => entries.get(tabId),
    updatePopup(tabId, patch) {
      const existing = entries.get(tabId);
      if (!existing) return;
      entries.set(tabId, { ...existing, ...patch });
    },
  };
}

export type ManagedPopupWindowOptions = Electron.BrowserWindowConstructorOptions & {
  readonly webContents?: Electron.WebContents;
};

export interface PreviewPopupLifecycleOptions {
  readonly openerTabId?: string;
  readonly isAgentOrBackground?: () => boolean;
  readonly isAgent?: (popupOrSourceTabId: string) => boolean;
  readonly getAllowedLoopbackOrigin?: () => string | null;
  readonly egress?: Pick<AgentEgressOptions, "lookup" | "failClosedOnDnsError">;
  readonly onEgressBlocked?: (url: string, reason: string) => void;
  /** Agent clicks reach window.open() after an await without Chromium's gesture flag, so gesture checks are waived while limits/egress/show:false still hold. */
  readonly isAgentDriven?: (tabId: string) => boolean;
  readonly onLimitRefused?: (sourceTabId: string, limit: string) => void;
  /** Prompt-only preload for popups; without it popups load no preload and window.prompt() throws. */
  readonly popupPreload?: string | undefined;
  readonly registry?: ManagedPopupRegistry;
  readonly createManagedHost?: (
    options: ManagedPopupWindowOptions,
    meta: {
      readonly tabId: string;
      readonly openerTabId: string;
      readonly url: string;
      readonly hidden: boolean;
    },
  ) => ManagedPopupHost;
  readonly nextPopupTabId?: () => string;
  readonly onAttachWebContents?: (
    contents: Electron.WebContents,
    meta: { readonly tabId: string; readonly openerTabId: string },
  ) => (() => void) | void;
}

interface PendingPopupRequest {
  readonly targetOrigin: string;
  readonly url: string;
  readonly hidden: boolean;
}

interface LivePopupEntry {
  readonly tabId: string;
  readonly host: ManagedPopupHost;
  readonly detach: () => void;
  adopted: boolean;
  hidden: boolean;
  readonly record: () => ManagedPopupTabRecord;
}

export const createPreviewPopupLifecycle = (
  owner: Electron.WebContents,
  beforeInput: (contents: Electron.WebContents, input: Electron.Input) => void,
  options?: PreviewPopupLifecycleOptions,
) => {
  const openerTabId = options?.openerTabId ?? `owner-${typeof owner.id === "number" ? owner.id : 0}`;
  let popupSequence = 0;
  const allocatePopupTabId = () =>
    options?.nextPopupTabId ? options.nextPopupTabId() : `${openerTabId}:popup:${++popupSequence}`;

  const popups = new Map<string, LivePopupEntry>();
  const pending = new Map<Electron.WebContents, Array<PendingPopupRequest>>();
  let creations = 0;
  let disposed = false;
  const activatedChildren = new WeakSet<Electron.WebContents>();
  const guardActivationFrom = (sourceTabId: string) => (
    event: Electron.Event,
    child: Electron.WebContents,
    _disposition: Electron.HandlerDetails["disposition"],
    userGesture: boolean,
  ) => {
    // Electron 45's private native event carries Chromium's gesture flag. HandlerDetails omits it.
    // Chromium discards the child when the event is cancelled. It has no BrowserWindow yet.
    if (userGesture === true || options?.isAgentDriven?.(sourceTabId) === true) activatedChildren.add(child);
    else event.preventDefault();
  };
  const guardOwnerActivation = guardActivationFrom(openerTabId);
  const guardManagedWindows = options?.createManagedHost !== undefined && typeof owner.prependListener === "function";
  let lastOwnerOrigin: string | undefined = (() => {
    try {
      return owner.isDestroyed() ? undefined : popupWebOrigin(owner.getURL());
    } catch {
      return undefined;
    }
  })();

  const destroyEntry = (entry: LivePopupEntry) => {
    popups.delete(entry.tabId);
    try {
      options?.registry?.unregisterPopup(entry.tabId);
    } catch {
    }
    try {
      entry.detach();
    } catch {
    }
    try {
      if (!entry.host.isDestroyed()) entry.host.destroy();
    } catch {
    }
  };

  const closeUnadoptedPopups = () => {
    for (const entry of [...popups.values()]) {
      if (!entry.adopted) destroyEntry(entry);
    }
  };

  const dispose = () => {
    if (disposed) return;
    disposed = true;
    try {
      owner.off("destroyed", dispose);
      owner.off("did-navigate", onOwnerNavigate);
      owner.off("did-create-window", rootWindowCreated);
      if (guardManagedWindows) (owner as NodeJS.EventEmitter).removeListener("-add-new-contents", guardOwnerActivation);
      if (!owner.isDestroyed()) owner.setWindowOpenHandler(() => ({ action: "deny" }));
    } catch {
    } finally {
      pending.clear();
      // Destroy bypasses page beforeunload handlers when the owning tab is gone.
      for (const entry of [...popups.values()]) {
        destroyEntry(entry);
      }
      popups.clear();
    }
  };

  const onOwnerNavigate = (_event?: Electron.Event, navigatedUrl?: string) => {
    creations = 0;
    let url = typeof navigatedUrl === "string" && navigatedUrl.length > 0 ? navigatedUrl : "";
    if (!url) {
      try {
        url = owner.isDestroyed() ? "" : owner.getURL();
      } catch {
        url = "";
      }
    }
    const nextOrigin = popupWebOrigin(url);
    if (lastOwnerOrigin !== undefined && nextOrigin !== lastOwnerOrigin) {
      closeUnadoptedPopups();
    }
    if (nextOrigin !== undefined) {
      lastOwnerOrigin = nextOrigin;
    }
  };

  const attachHost = (
    source: Electron.WebContents,
    depth: number,
    request: PendingPopupRequest | undefined,
    host: ManagedPopupHost,
    presetTabId?: string,
  ): ManagedPopupTabRecord | null => {
    if (disposed || !request || owner.isDestroyed()) {
      try {
        if (!host.isDestroyed()) host.destroy();
      } catch {
      }
      return null;
    }
    const tabId = presetTabId ?? allocatePopupTabId();
    const contents = host.webContents;
    const inheritedOrigin = request.targetOrigin;
    const guardActivation = guardActivationFrom(tabId);
    const childCreated = (child: Electron.BrowserWindow) => adoptNativeWindow(contents, depth + 1, child);
    const input = (_event: Electron.Event, value: Electron.Input) => beforeInput(contents, value);
    const blockUnsafeNavigation = (event: Electron.Event, url: string) => {
      // Blank documents inherit their creator's origin. HTTP(S) may change
      // origins for provider -> consent -> callback; Chromium enforces SOP.
      if (!isBlankPopupUrl(url) && !popupWebOrigin(url)) event.preventDefault();
    };
    const disposeEgress = attachAgentEgressGuard(contents as never, {
      isAgent: () => options?.isAgent?.(tabId) === true,
      ...(options?.getAllowedLoopbackOrigin ? { getAllowedLoopbackOrigin: options.getAllowedLoopbackOrigin } : {}),
      fallbackOriginUrl: inheritedOrigin,
      ...(options?.egress?.lookup ? { lookup: options.egress.lookup } : {}),
      failClosedOnDnsError: options?.egress?.failClosedOnDnsError ?? true,
      ...(options?.onEgressBlocked ? { onBlocked: options.onEgressBlocked } : {}),
    });
    const disposeAttached = options?.onAttachWebContents?.(contents, { tabId, openerTabId });
    let currentUrl = request.url;
    const onPopupNavigate = (_event?: Electron.Event, navigatedUrl?: string) => {
      let nextUrl = typeof navigatedUrl === "string" && navigatedUrl.length > 0 ? navigatedUrl : "";
      if (!nextUrl) {
        try {
          nextUrl = contents.isDestroyed() ? "" : contents.getURL();
        } catch {
          nextUrl = "";
        }
      }
      if (!nextUrl) return;
      currentUrl = nextUrl;
      try {
        options?.registry?.updatePopup?.(tabId, { url: nextUrl });
      } catch {
      }
    };
    const closed = () => {
      const current = popups.get(tabId);
      if (!current) return;
      popups.delete(tabId);
      pending.delete(contents);
      try {
        options?.registry?.unregisterPopup(tabId);
      } catch {
      }
      try {
        current.detach();
      } catch {
      }
    };
    const detach = () => {
      try {
        disposeAttached?.();
      } catch {
      }
      try {
        disposeEgress();
      } catch {
      }
      try {
        contents.off("will-navigate", blockUnsafeNavigation);
        contents.off("will-redirect", blockUnsafeNavigation);
        contents.off("did-navigate", onPopupNavigate);
        contents.off("did-navigate-in-page", onPopupNavigate);
        contents.off("did-create-window", childCreated);
        contents.off("before-input-event", input);
        contents.off("destroyed", closed);
        if (guardManagedWindows) (contents as NodeJS.EventEmitter).removeListener("-add-new-contents", guardActivation);
      } catch {
      }
      try {
        host.off?.("closed", closed);
      } catch {
      }
    };

    const entry: LivePopupEntry = {
      tabId,
      host,
      detach,
      adopted: false,
      hidden: request.hidden,
      record: () => ({
        tabId,
        openerTabId,
        webContents: contents,
        url: currentUrl,
        openerOrigin: lastOwnerOrigin,
        hidden: entry.hidden,
        openedHidden: request.hidden,
        sourceWebContentsId: source.id,
        adopted: entry.adopted,
        asksPerson: () => options?.isAgentDriven?.(tabId) !== true,
        reveal: () => {
          if (entry.host.isDestroyed()) return;
          entry.hidden = false;
          entry.host.show?.();
          options?.registry?.updatePopup?.(tabId, { hidden: false });
        },
        close: () => { if (popups.get(tabId) === entry) destroyEntry(entry); },
      }),
    };

    popups.set(tabId, entry);
    contents.setIgnoreMenuShortcuts(true);
    contents.setWindowOpenHandler((details) => open(contents, tabId, depth, inheritedOrigin, details));
    if (guardManagedWindows) contents.prependListener("-add-new-contents", guardActivation);
    contents.on("will-navigate", blockUnsafeNavigation);
    contents.on("will-redirect", blockUnsafeNavigation);
    contents.on("did-navigate", onPopupNavigate);
    contents.on("did-navigate-in-page", onPopupNavigate);
    contents.on("did-create-window", childCreated);
    contents.on("before-input-event", input);
    contents.on("destroyed", closed);
    host.once?.("closed", closed);

    const record = entry.record();
    options?.registry?.registerPopup(record);
    return record;
  };

  const open = (
    source: Electron.WebContents,
    sourceTabId: string,
    depth: number,
    inheritedOrigin: string | undefined,
    details: Electron.HandlerDetails,
  ): Electron.WindowOpenHandlerResponse => {
    if (disposed || owner.isDestroyed() || source.isDestroyed()) return { action: "deny" };
    const origin = isBlankPopupUrl(source.getURL())
      ? inheritedOrigin
      : popupWebOrigin(source.getURL());
    const targetOrigin = isBlankPopupUrl(details.url) ? origin : popupWebOrigin(details.url);
    const reserved = [...pending.values()].reduce((count, requests) => count + requests.length, 0);
    if (!targetOrigin) return { action: "deny" };
    const agentDriven = options?.isAgentDriven?.(sourceTabId) === true;
    const maxLive = agentDriven ? MAX_LIVE_AGENT_POPUPS : MAX_LIVE_POPUPS;
    const limit =
      depth >= MAX_POPUP_DEPTH
        ? `popups are nested ${MAX_POPUP_DEPTH} deep`
        : popups.size + reserved >= maxLive
          ? `${maxLive} tabs and popups opened from this tab are still open`
          : creations >= MAX_POPUPS_PER_DOCUMENT
            ? `this page already opened ${MAX_POPUPS_PER_DOCUMENT}`
            : null;
    if (limit !== null) {
      if (agentDriven) options?.onLimitRefused?.(sourceTabId, limit);
      return { action: "deny" };
    }
    if (options?.isAgent?.(sourceTabId) === true && !isBlankPopupUrl(details.url)) {
      const sourceUrl = isBlankPopupUrl(source.getURL()) ? (inheritedOrigin ?? "") : source.getURL();
      const verdict = checkAgentPopupOpenUrl(details.url, {
        sourceUrl,
        allowedLoopbackOrigin: options.getAllowedLoopbackOrigin?.() ?? null,
      });
      if (!verdict.allowed) {
        options.onEgressBlocked?.(details.url, verdict.reason);
        return { action: "deny" };
      }
    }
    if (!guardManagedWindows) creations += 1;
    const hidden = options?.isAgentOrBackground?.() === true;
    const request: PendingPopupRequest = { targetOrigin, url: details.url, hidden };
    const overrideBrowserWindowOptions: Electron.BrowserWindowConstructorOptions = {
      autoHideMenuBar: true,
      ...(hidden ? { show: false, focusable: false, paintWhenInitiallyHidden: true } : {}),
      // @ts-expect-error: Electron clears an inherited opener preload when preload is explicitly undefined (no popupPreload).
      webPreferences: {
        // Pin cookies/profile to the source session and strip guest bridges; popups get only their prompt preload.
        session: source.session,
        preload: options?.popupPreload,
        backgroundThrottling: true,
        additionalArguments: [],
        contextIsolation: true,
        nodeIntegration: false,
        nodeIntegrationInSubFrames: false,
        nodeIntegrationInWorker: false,
        sandbox: true,
        webviewTag: false,
      },
    };

    const createManagedHost = options?.createManagedHost;
    if (createManagedHost) {
      return {
        action: "allow",
        outlivesOpener: false,
        overrideBrowserWindowOptions,
        createWindow: (windowOptions) => {
          const incoming = windowOptions as ManagedPopupWindowOptions;
          // Electron still calls its managed factory after a prepended listener cancels the event.
          // Return the unhosted child to Electron so the native cancellation can destroy it.
          if (guardManagedWindows && incoming.webContents && !activatedChildren.delete(incoming.webContents)) {
            return incoming.webContents;
          }
          if (guardManagedWindows) creations += 1;
          const tabId = allocatePopupTabId();
          const mergedOptions: ManagedPopupWindowOptions = {
            ...overrideBrowserWindowOptions,
            ...incoming,
            // Always enforce hardened webPreferences (never allow incoming windowOptions to reinstate preload/nodeIntegration/sandbox=false).
            webPreferences: {
              ...(incoming.webPreferences ?? {}),
              ...overrideBrowserWindowOptions.webPreferences,
            },
            ...(hidden ? { show: false, focusable: false, paintWhenInitiallyHidden: true } : {}),
          };
          const host = createManagedHost(mergedOptions, {
            tabId,
            openerTabId,
            url: details.url,
            hidden,
          });
          attachHost(source, depth + 1, request, host, tabId);
          return host.webContents;
        },
      };
    }

    const requests = pending.get(source) ?? [];
    requests.push(request);
    pending.set(source, requests);
    return {
      action: "allow",
      outlivesOpener: false,
      overrideBrowserWindowOptions,
    };
  };

  const adoptNativeWindow = (
    source: Electron.WebContents,
    depth: number,
    window: Electron.BrowserWindow,
  ) => {
    const requests = pending.get(source);
    const request = requests?.shift();
    if (!requests?.length) pending.delete(source);
    attachHost(source, depth, request, window);
  };

  const rootWindowCreated = (window: Electron.BrowserWindow) => adoptNativeWindow(owner, 1, window);
  owner.on("destroyed", dispose);
  owner.on("did-navigate", onOwnerNavigate);
  owner.on("did-create-window", rootWindowCreated);
  if (guardManagedWindows) owner.prependListener("-add-new-contents", guardOwnerActivation);

  return {
    open: (details: Electron.HandlerDetails) => open(owner, openerTabId, 0, undefined, details),
    listPopups: (): ReadonlyArray<ManagedPopupTabRecord> => [...popups.values()].map((entry) => entry.record()),
    adoptPopup: (tabId: string): boolean => {
      const entry = popups.get(tabId);
      if (!entry) return false;
      entry.adopted = true;
      options?.registry?.updatePopup?.(tabId, { adopted: true });
      return true;
    },
    closeUnadoptedPopups,
    dispose,
  };
};

export const previewWindowOpenAction = (details: {
  readonly url: string;
  readonly disposition: Electron.HandlerDetails["disposition"];
  readonly postBody?: Electron.PostBody;
  readonly frameName?: string;
  readonly features?: string;
}): "popup" | "new-tab" | "deny" => {
  if (details.features !== undefined || details.frameName !== undefined) {
    const decision = decideBrowserWindowOpenRequest({
      url: details.url,
      disposition: details.disposition,
      ...(details.frameName !== undefined ? { frameName: details.frameName } : {}),
      ...(details.features !== undefined ? { features: details.features } : {}),
      hasPostBody: details.postBody !== undefined,
    });
    if (decision.kind === "deny") return "deny";
    return decision.kind === "popup" ? "popup" : "new-tab";
  }
  if (isBlankPopupUrl(details.url)) return "popup";
  if (!popupWebOrigin(details.url)) return "deny";
  if (details.disposition === "new-window" || details.postBody) return "popup";
  return details.disposition === "foreground-tab" || details.disposition === "background-tab"
    ? "new-tab"
    : "popup";
};
