// MV3 Service Worker / Event Page bootstrap: cross-browser runtime adapter (Chromium, Firefox 128+,
// Safari Web Extension), watchdog alarm (0.5m), storage.session rehydration, orphan attachment
// reconciliation (10s grace), deferred update reload, DNS-rebinding & private-IP network guard,
// RPC routing, and popup/options UI message bridge.

import { PersistentIdentityStore, type ProfileIdentity } from "./auth.ts";
import {
  computeAdvertisedCapabilities,
  detectRuntimeCapabilities,
  getBrowserApi,
  type BrowserRuntimeCapabilities,
} from "./browserRuntime.ts";
import { DebuggerManager, ORPHAN_RECONCILE_GRACE_MS } from "./debugger.ts";
import { DownloadGuardManager } from "./downloads.ts";
import { HumanYieldManager } from "./humanYield.ts";
import { NativePortManager } from "./nativePort.ts";
import {
  NetworkNavigationGuard,
  WEB_REQUEST_URL_FILTER_PATTERNS,
} from "./networkGuard.ts";
import {
  BridgeOperationError,
  NATIVE_HOST_NAME,
  PROTOCOL_VERSION,
  isRecord,
  type BridgeConnectionStatus,
  type BridgeUiSnapshot,
  type CdpCallFrame,
  type ControlledTabUiInfo,
  type LifecycleReqFrame,
  type UiMessage,
} from "./protocol.ts";
import { TabLifecycleManager, type TabLifecycleSessionSnapshot } from "./tabLifecycle.ts";
import { UrlGuard } from "./urlGuard.ts";

export const WATCHDOG_ALARM_NAME = "goat-bridge-watchdog";
export const DEFERRED_RELOAD_ALARM_NAME = "goat-bridge-deferred-reload";
export const SESSION_STATE_KEY = "goatBridge.sessionState";

interface PersistedSessionState {
  readonly agentTabIds: readonly number[];
  readonly claimedTabIds: readonly number[];
  readonly groupIdByThread: Readonly<Record<string, number>>;
  readonly threadByTabId: Readonly<Record<string, string>>;
  readonly expectedGroupByTabId: Readonly<Record<string, number>>;
  readonly pausedTabIds: readonly number[];
  readonly mustLookAgainTabIds: readonly number[];
  readonly blockedHosts: readonly string[];
  readonly allowlistedPrivateHosts: readonly string[];
  readonly quarantinedHosts: Readonly<Record<string, string>>;
  readonly profileLabel: string;
  readonly epoch: string | null;
}

function unsupportedDebuggerError(op: string): BridgeOperationError {
  return new BridgeOperationError({
    code: "unsupported_browser_api",
    message: `Operation "${op}" requires the Chromium debugger API, which is unavailable in this browser.`,
    nothingSent: true,
  });
}

export class BridgeController {
  readonly api: ChromeGlobalApi;
  readonly capabilities: BrowserRuntimeCapabilities;
  readonly urlGuard: UrlGuard;
  readonly networkGuard: NetworkNavigationGuard;
  readonly identityStore: PersistentIdentityStore;
  readonly humanYield: HumanYieldManager;
  readonly debuggerManager: DebuggerManager;
  readonly tabLifecycle: TabLifecycleManager;
  readonly downloadGuard: DownloadGuardManager;
  readonly nativePort: NativePortManager;

  private updatePending = false;
  private cachedIdentity: ProfileIdentity | null = null;
  private cachedFileSchemeAllowed = false;
  private started = false;
  private readyPromise: Promise<void>;
  private resolveReady: () => void = () => {};

  constructor(browserApi?: ChromeGlobalApi) {
    const resolvedApi = browserApi ?? getBrowserApi();
    if (!resolvedApi) {
      throw new Error("WebExtension runtime API (browser/chrome) is unavailable.");
    }
    this.api = resolvedApi;
    this.capabilities = detectRuntimeCapabilities(resolvedApi);
    this.readyPromise = new Promise<void>((resolve) => {
      this.resolveReady = resolve;
    });
    this.urlGuard = new UrlGuard();
    this.identityStore = new PersistentIdentityStore(resolvedApi.storage.local);

    this.networkGuard = new NetworkNavigationGuard(this.urlGuard, {
      isTrackedOrAttachedTab: (tabId) =>
        this.debuggerManager.isAttached(tabId) ||
        this.tabLifecycle.getTrackedTabIds().has(tabId),
      onViolation: (violation) => {
        if (this.debuggerManager.isAttached(violation.tabId)) {
          void this.debuggerManager.detachTab(violation.tabId);
        }
      },
      onQuarantineUpdated: () => {
        void this.persistSessionState();
      },
      isFileSchemeAllowed: () => this.cachedFileSchemeAllowed,
    });

    const isAllowedFileScheme = async (): Promise<boolean> => {
      try {
        if (typeof resolvedApi.extension?.isAllowedFileSchemeAccess !== "function") {
          this.cachedFileSchemeAllowed = false;
          return false;
        }
        const allowed = await resolvedApi.extension.isAllowedFileSchemeAccess();
        this.cachedFileSchemeAllowed = allowed === true;
        return this.cachedFileSchemeAllowed;
      } catch {
        this.cachedFileSchemeAllowed = false;
        return false;
      }
    };

    this.humanYield = new HumanYieldManager({
      emitYield: (frame) => {
        this.nativePort.sendFrame(frame);
        this.updateActionBadge();
      },
      emitResume: (frame) => {
        this.debuggerManager.resetTabControlStateAfterHandBack(frame.tabId);
        this.nativePort.sendFrame(frame);
        this.updateActionBadge();
      },
      onPauseStateChanged: () => {
        void this.persistSessionState();
        this.updateActionBadge();
      },
      onMustLookAgainChanged: () => {
        void this.persistSessionState();
      },
      detachTabOnYield: async (tabId) => {
        await this.debuggerManager.detachTab(tabId);
      },
      sendIsolatedEval: async (tabId, expression, awaitPromise) => {
        return this.debuggerManager.evaluateInIsolatedWorld(tabId, expression, awaitPromise);
      },
    });

    this.debuggerManager = new DebuggerManager(
      {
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
        getWindow: (windowId) => resolvedApi.windows.get(windowId).catch(() => null),
        isAllowedFileSchemeAccess: isAllowedFileScheme,
        getExtensionId: () => resolvedApi.runtime.id,
      },
      this.urlGuard,
      this.humanYield,
      {
        emitCdpEvent: (frame) => {
          this.nativePort.sendFrame(frame);
        },
        emitCdpDetach: (frame) => {
          this.nativePort.sendFrame(frame);
        },
        emitHumanYield: (frame) => {
          this.nativePort.sendFrame(frame);
        },
        emitTabRemoved: (frame) => {
          this.nativePort.sendFrame(frame);
        },
        onAttachedTabsChanged: () => {
          this.updateActionBadge();
          this.maybeApplyDeferredUpdateReload();
        },
        onCdpNetworkInspect: (tabId, method, params) => {
          return this.networkGuard.handleCdpEvent(tabId, method, params) !== null;
        },
      },
    );

    this.tabLifecycle = new TabLifecycleManager(
      {
        getTab: (tabId) => resolvedApi.tabs.get(tabId).catch(() => null),
        queryTabs: (query) => resolvedApi.tabs.query(query),
        createTab: (props) => resolvedApi.tabs.create(props),
        removeTab: (tabId) => resolvedApi.tabs.remove(tabId),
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
        isAllowedFileSchemeAccess: isAllowedFileScheme,
      },
      this.urlGuard,
      {
        emitTabUpdated: (frame) => {
          this.nativePort.sendFrame(frame);
        },
        emitTabRemoved: (frame) => {
          this.humanYield.clearTab(frame.tabId);
          this.nativePort.sendFrame(frame);
        },
        onTabDraggedOut: async (tabId) => {
          await this.humanYield.triggerYield(tabId, "tab_dragged_out");
        },
        onSessionStateChanged: () => {
          void this.persistSessionState();
        },
      },
    );

    this.downloadGuard = new DownloadGuardManager(
      {
        hasDownloadsPermission: async () => {
          if (!this.capabilities.supportsOptionalDownloads) return false;
          const granted = await resolvedApi.permissions
            .contains({ permissions: ["downloads"] })
            .catch(() => false);
          return (
            granted &&
            typeof resolvedApi.downloads?.onDeterminingFilename?.addListener === "function"
          );
        },
        hasNotificationsPermission: () =>
          this.capabilities.supportsOptionalNotifications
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
      },
      (frame) => {
        this.nativePort.sendFrame(frame);
      },
    );

    this.nativePort = new NativePortManager(
      {
        connectNative: (hostName) => resolvedApi.runtime.connectNative(hostName),
        getExtensionId: () => resolvedApi.runtime.id,
        getExtensionVersion: () => resolvedApi.runtime.getManifest().version,
        getUserAgent: () => (typeof navigator !== "undefined" ? navigator.userAgent : ""),
        getCapabilities: () => computeAdvertisedCapabilities(this.capabilities),
        identityStore: this.identityStore,
      },
      {
        onLifecycleReq: (req, effectiveBudgetMs) => this.handleLifecycleReq(req, effectiveBudgetMs),
        onCdpCall: (req, effectiveBudgetMs) => this.handleCdpCall(req, effectiveBudgetMs),
        getAttachedTabIds: () => this.debuggerManager.getAttachedTabIds(),
        onStatusChange: () => {
          this.updateActionBadge();
        },
        onAuthenticated: () => {
          void this.persistSessionState();
          this.updateActionBadge();
        },
        onDisconnected: () => {
          this.downloadGuard.disarmAll();
          void this.tabLifecycle.dissolveEmptyAgentGroups();
          this.updateActionBadge();
        },
      },
    );
  }

  async start(): Promise<void> {
    if (this.started) return;
    this.started = true;

    this.registerBrowserListeners();
    try {
      this.cachedIdentity = await this.identityStore.loadOrCreate();
      await this.rehydrateSessionState();
      if (typeof this.api.extension?.isAllowedFileSchemeAccess === "function") {
        try {
          this.cachedFileSchemeAllowed = (await this.api.extension.isAllowedFileSchemeAccess()) === true;
        } catch {
          this.cachedFileSchemeAllowed = false;
        }
      }
      if (this.capabilities.supportsOptionalDownloads) {
        await this.downloadGuard.cleanupOrphanListenerOnBoot();
      }
    } finally {
      this.resolveReady();
    }

    this.api.alarms.create(WATCHDOG_ALARM_NAME, { periodInMinutes: 0.5 });
    void this.nativePort.connect();

    if (this.capabilities.hasDebugger) {
      void this.debuggerManager.reconcileOrphanAttachments(
        this.tabLifecycle.getTrackedTabIds(),
        () => this.nativePort.isAuthenticated(),
        ORPHAN_RECONCILE_GRACE_MS,
      );
    }

    this.updateActionBadge();
  }

  private registerBrowserListeners(): void {
    const api = this.api;

    if (api.debugger) {
      api.debugger.onEvent.addListener((source, method, params) => {
        void this.readyPromise.then(() => {
          this.debuggerManager.handleDebuggerEvent(source, method, params);
        });
      });
      api.debugger.onDetach.addListener((source, reason) => {
        void this.readyPromise.then(() => this.debuggerManager.handleDebuggerDetach(source, reason));
      });
    }

    if (this.capabilities.hasWebRequest && api.webRequest) {
      const filter: chrome.webRequest.RequestFilter = {
        urls: [...WEB_REQUEST_URL_FILTER_PATTERNS],
      };
      try {
        api.webRequest.onBeforeRequest.addListener((details) => {
          return this.networkGuard.handleWebRequestBefore(details);
        }, filter);
        api.webRequest.onBeforeRedirect.addListener((details) => {
          void this.readyPromise.then(() => {
            this.networkGuard.handleWebRequestRedirect(details);
          });
        }, filter);
        api.webRequest.onResponseStarted.addListener((details) => {
          void this.readyPromise.then(() => {
            this.networkGuard.handleWebRequestResponseStarted(details);
          });
        }, filter);
      } catch {
        // Some runtimes restrict webRequest filters; navigation + CDP guards remain active.
      }
    }

    if (api.webNavigation) {
      api.webNavigation.onBeforeNavigate.addListener((details) => {
        void this.readyPromise.then(() => {
          this.networkGuard.handleWebNavigation(details);
        });
      });
      api.webNavigation.onCommitted.addListener((details) => {
        void this.readyPromise.then(() => {
          this.networkGuard.handleWebNavigation(details);
        });
      });
    }

    api.tabs.onUpdated.addListener((tabId, changeInfo, tab) => {
      void this.readyPromise.then(async () => {
        let allowFile = false;
        if (typeof api.extension?.isAllowedFileSchemeAccess === "function") {
          try {
            allowFile = (await api.extension.isAllowedFileSchemeAccess()) === true;
          } catch {
            allowFile = false;
          }
        }
        this.cachedFileSchemeAllowed = allowFile;
        this.networkGuard.handleTabUpdated(tabId, changeInfo, tab, allowFile);
        this.tabLifecycle.handleTabUpdated(tabId, changeInfo, tab);
      });
    });

    api.tabs.onRemoved.addListener((tabId) => {
      void this.readyPromise.then(() => {
        this.tabLifecycle.handleTabRemoved(tabId);
        this.downloadGuard.disarmTab(tabId);
      });
    });

    api.alarms.onAlarm.addListener((alarm) => {
      void this.readyPromise.then(() => {
        if (alarm.name === WATCHDOG_ALARM_NAME) {
          this.nativePort.ensureConnected();
          this.maybeApplyDeferredUpdateReload();
        } else if (alarm.name === DEFERRED_RELOAD_ALARM_NAME) {
          this.maybeApplyDeferredUpdateReload();
        }
      });
    });

    if (api.runtime.onUpdateAvailable) {
      api.runtime.onUpdateAvailable.addListener(() => {
        this.updatePending = true;
        if (!this.maybeApplyDeferredUpdateReload()) {
          api.alarms.create(DEFERRED_RELOAD_ALARM_NAME, { periodInMinutes: 1 });
        }
      });
    }

    api.runtime.onMessage.addListener((message, sender, sendResponse) => {
      if (sender.id !== api.runtime.id) {
        return undefined;
      }
      if (!isUiMessage(message)) {
        return undefined;
      }
      void this.readyPromise
        .then(() => this.handleUiMessage(message))
        .then((res) => sendResponse({ ok: true, data: res }))
        .catch((err: unknown) =>
          sendResponse({ ok: false, error: err instanceof Error ? err.message : String(err) }),
        );
      return true;
    });
  }

  private maybeApplyDeferredUpdateReload(): boolean {
    if (!this.updatePending) return false;
    if (
      this.nativePort.getInFlightRpcCount() > 0 ||
      this.debuggerManager.getAttachedTabIds().length > 0
    ) {
      return false;
    }
    this.updatePending = false;
    void this.api.alarms.clear(DEFERRED_RELOAD_ALARM_NAME).catch(() => {});
    this.api.runtime.reload();
    return true;
  }

  private async handleLifecycleReq(
    req: LifecycleReqFrame,
    _effectiveBudgetMs: number,
  ): Promise<unknown> {
    const payload = req.payload ?? {};
    switch (req.op) {
      case "open_tab": {
        const threadKey = readString(payload, "threadKey", "default");
        const url = readRequiredString(payload, "url");
        return this.tabLifecycle.openTab(threadKey, url);
      }
      case "list_tabs":
        return this.tabLifecycle.listTabs();
      case "claim_user_tab": {
        const threadKey = readString(payload, "threadKey", "default");
        const externalTabId = readRequiredNumber(payload, "externalTabId", "tabId");
        const expectedUrl = readOptionalString(payload, "expectedUrl");
        const expectedOrigin = readOptionalString(payload, "expectedOrigin");
        const expectedTitle = readOptionalString(payload, "expectedTitle");
        return this.tabLifecycle.claimUserTab({
          threadKey,
          externalTabId,
          ...(expectedUrl !== undefined ? { expectedUrl } : {}),
          ...(expectedOrigin !== undefined ? { expectedOrigin } : {}),
          ...(expectedTitle !== undefined ? { expectedTitle } : {}),
        });
      }
      case "attach_tab": {
        const tabId = readRequiredNumber(payload, "externalTabId", "tabId");
        if (!this.capabilities.hasDebugger) {
          throw unsupportedDebuggerError("attach_tab");
        }
        return this.debuggerManager.attachTab(tabId);
      }
      case "detach_tab": {
        const tabId = readRequiredNumber(payload, "externalTabId", "tabId");
        await this.debuggerManager.detachTab(tabId);
        return { detached: true };
      }
      case "close_tab": {
        const tabId = readRequiredNumber(payload, "externalTabId", "tabId");
        const allowUserOwned = payload["allowUserOwned"] === true;
        this.tabLifecycle.assertCanCloseTab(tabId, { allowUserOwned });
        await this.debuggerManager.detachTab(tabId);
        await this.tabLifecycle.closeTab(tabId, { allowUserOwned });
        this.humanYield.clearTab(tabId);
        this.downloadGuard.disarmTab(tabId);
        return { closed: true };
      }
      case "arm_download_guard": {
        const tabId = readRequiredNumber(payload, "externalTabId", "tabId");
        const sessionSlug = readString(payload, "sessionSlug", "session");
        const durationMs =
          typeof payload["durationMs"] === "number" ? payload["durationMs"] : undefined;
        return this.downloadGuard.armDownloadGuard(tabId, sessionSlug, durationMs);
      }
      case "notify_turn_ended": {
        const threadKey = readOptionalString(payload, "threadKey");
        const tabIds =
          threadKey !== undefined ? this.tabLifecycle.getTabIdsForThread(threadKey) : undefined;
        await this.debuggerManager.notifyTurnEnded(tabIds);
        return { detached: true };
      }
      case "sync_blocked_hosts": {
        const hosts = Array.isArray(payload["hosts"])
          ? payload["hosts"].filter((h): h is string => typeof h === "string")
          : [];
        this.tabLifecycle.syncBlockedHosts(hosts);
        // Preserve existing allowlistedPrivateHosts unless explicitly provided (A-Gate P0-1).
        if (Array.isArray(payload["allowlistedPrivateHosts"])) {
          const allowlisted = payload["allowlistedPrivateHosts"].filter(
            (h): h is string => typeof h === "string",
          );
          this.urlGuard.setAllowlistedPrivateHosts(allowlisted);
        }
        await this.persistSessionState();
        return {
          count: hosts.length,
          allowlistedCount: this.urlGuard.getAllowlistedPrivateHosts().length,
        };
      }
      case "sync_allowlisted_hosts": {
        const hosts = Array.isArray(payload["hosts"])
          ? payload["hosts"].filter((h): h is string => typeof h === "string")
          : [];
        this.urlGuard.setAllowlistedPrivateHosts(hosts);
        await this.persistSessionState();
        return { count: this.urlGuard.getAllowlistedPrivateHosts().length };
      }
      default:
        throw new BridgeOperationError({
          code: "unsupported_op",
          message: `Unsupported lifecycle operation: ${String(req.op)}`,
          nothingSent: true,
        });
    }
  }

  private async handleCdpCall(
    req: CdpCallFrame,
    effectiveBudgetMs: number,
  ): Promise<Record<string, unknown>> {
    if (!this.capabilities.hasDebugger) {
      throw unsupportedDebuggerError(req.method);
    }
    try {
      return await this.debuggerManager.sendCommand(
        req.tabId,
        req.method,
        req.params,
        req.sessionId,
        effectiveBudgetMs,
      );
    } finally {
      this.maybeApplyDeferredUpdateReload();
    }
  }

  private async handleUiMessage(message: UiMessage): Promise<BridgeUiSnapshot> {
    switch (message.type) {
      case "goat.ui.get_status":
        return this.buildUiSnapshot();
      case "goat.ui.set_profile_label": {
        const saved = await this.identityStore.saveProfileLabel(message.profileLabel);
        this.cachedIdentity = await this.identityStore.loadOrCreate();
        await this.persistSessionState();
        if (this.nativePort.isAuthenticated()) {
          await this.nativePort.reconnectNow();
        }
        const snap = await this.buildUiSnapshot();
        return { ...snap, profileLabel: saved };
      }
      case "goat.ui.take_over_tab":
        await this.humanYield.triggerYield(message.tabId, "take_over_button");
        return this.buildUiSnapshot();
      case "goat.ui.hand_back_tab":
        this.humanYield.handBack(message.tabId);
        return this.buildUiSnapshot();
      case "goat.ui.detach_all":
        await this.debuggerManager.detachAll();
        return this.buildUiSnapshot();
      case "goat.ui.reconnect":
        await this.nativePort.reconnectNow();
        return this.buildUiSnapshot();
    }
  }

  private async buildUiSnapshot(): Promise<BridgeUiSnapshot> {
    const api = this.api;
    const identity = this.cachedIdentity ?? (await this.identityStore.loadOrCreate());
    this.cachedIdentity = identity;

    const trackedIds = new Set<number>([
      ...this.tabLifecycle.getTrackedTabIds(),
      ...this.debuggerManager.getAttachedTabIds(),
      ...this.humanYield.getPausedTabIds(),
    ]);

    const controlledTabs: ControlledTabUiInfo[] = [];
    for (const tabId of trackedIds) {
      const tab = await api.tabs.get(tabId).catch(() => null);
      if (!tab) continue;
      const rawUrl = tab.url ?? tab.pendingUrl ?? "";
      let origin = "";
      try {
        origin = new URL(rawUrl).origin;
      } catch {
        origin = rawUrl;
      }
      const pause = this.humanYield.getPauseState(tabId);
      controlledTabs.push({
        tabId,
        title: tab.title ?? origin,
        origin,
        agentOwned: this.tabLifecycle.isAgentOwned(tabId),
        attached: this.debuggerManager.isAttached(tabId),
        paused: pause !== undefined,
        ...(pause !== undefined ? { pauseReason: pause.reason } : {}),
        mustLookAgain: this.humanYield.isMustLookAgain(tabId),
      });
    }

    const [downloadsGranted, notificationsGranted, fileAccess] = await Promise.all([
      this.capabilities.supportsOptionalDownloads
        ? api.permissions.contains({ permissions: ["downloads"] }).catch(() => false)
        : Promise.resolve(false),
      this.capabilities.supportsOptionalNotifications
        ? api.permissions.contains({ permissions: ["notifications"] }).catch(() => false)
        : Promise.resolve(false),
      (async (): Promise<boolean> => {
        if (typeof api.extension?.isAllowedFileSchemeAccess !== "function") return false;
        try {
          const allowed = (await api.extension.isAllowedFileSchemeAccess()) === true;
          this.cachedFileSchemeAllowed = allowed;
          return allowed;
        } catch {
          return false;
        }
      })(),
    ]);

    const lastError = this.nativePort.getLastError();
    const effectiveStatus = this.computeEffectiveStatus();

    return {
      status: effectiveStatus,
      profileLabel: identity.profileLabel,
      instanceIdShort: identity.instanceId.slice(0, 6),
      profileKey: this.nativePort.getProfileKey(),
      epoch: this.nativePort.getEpoch(),
      hostVersion: this.nativePort.getHostVersion(),
      extensionVersion: api.runtime.getManifest().version,
      nativeHostName: NATIVE_HOST_NAME,
      protocolVersion: PROTOCOL_VERSION,
      lastErrorCode: lastError.code,
      lastErrorMessage: lastError.message,
      controlledTabs,
      downloadsPermissionGranted: downloadsGranted,
      downloadsApiAvailable: this.capabilities.supportsOptionalDownloads,
      notificationsPermissionGranted: notificationsGranted,
      fileSchemeAccessAllowed: fileAccess,
    };
  }

  private computeEffectiveStatus(): BridgeConnectionStatus {
    const base = this.nativePort.getStatus();
    if (base === "on" && this.humanYield.hasAnyPausedTab()) {
      return "paused";
    }
    return base;
  }

  private updateActionBadge(): void {
    const status = this.computeEffectiveStatus();
    const badgeConfig: Record<
      BridgeConnectionStatus,
      { readonly text: string; readonly color: string; readonly title: string }
    > = {
      off: { text: "", color: "#5C5C62", title: "GOAT Browser Bridge — Off" },
      connecting: { text: "...", color: "#5C5C62", title: "GOAT Browser Bridge — Connecting" },
      on: { text: "ON", color: "#0169CC", title: "GOAT Browser Bridge — Connected" },
      paused: { text: "||", color: "#5C5C62", title: "GOAT Browser Bridge — User in control" },
      error: { text: "!", color: "#D83A3A", title: "GOAT Browser Bridge — Attention needed" },
    };
    const cfg = badgeConfig[status];
    try {
      this.api.action.setBadgeText({ text: cfg.text });
      this.api.action.setBadgeBackgroundColor({ color: cfg.color });
      this.api.action.setTitle({ title: cfg.title });
    } catch {
      // Ignore action updates in headless/minimal contexts.
    }
  }

  private async rehydrateSessionState(): Promise<void> {
    const sessionArea = this.api.storage.session;
    if (!sessionArea) return;
    try {
      const raw = await sessionArea.get(SESSION_STATE_KEY);
      const data = raw[SESSION_STATE_KEY];
      if (!isRecord(data)) return;

      const snapshot: Partial<TabLifecycleSessionSnapshot> = {
        ...(Array.isArray(data["agentTabIds"])
          ? {
              agentTabIds: data["agentTabIds"].filter((v): v is number => typeof v === "number"),
            }
          : {}),
        ...(Array.isArray(data["claimedTabIds"])
          ? {
              claimedTabIds: data["claimedTabIds"].filter((v): v is number => typeof v === "number"),
            }
          : {}),
        ...(isRecord(data["groupIdByThread"])
          ? { groupIdByThread: filterNumberRecord(data["groupIdByThread"]) }
          : {}),
        ...(isRecord(data["threadByTabId"])
          ? { threadByTabId: filterStringRecord(data["threadByTabId"]) }
          : {}),
        ...(isRecord(data["expectedGroupByTabId"])
          ? { expectedGroupByTabId: filterNumberRecord(data["expectedGroupByTabId"]) }
          : {}),
      };
      this.tabLifecycle.rehydrate(snapshot);

      if (Array.isArray(data["pausedTabIds"])) {
        const paused = data["pausedTabIds"].filter((v): v is number => typeof v === "number");
        this.humanYield.rehydratePausedTabs(paused);
      }
      if (Array.isArray(data["mustLookAgainTabIds"])) {
        const lookAgain = data["mustLookAgainTabIds"].filter(
          (v): v is number => typeof v === "number",
        );
        this.humanYield.rehydrateMustLookAgainTabs(lookAgain);
      }
      if (Array.isArray(data["blockedHosts"])) {
        const hosts = data["blockedHosts"].filter((v): v is string => typeof v === "string");
        this.urlGuard.setBlockedHosts(hosts);
      }
      if (Array.isArray(data["allowlistedPrivateHosts"])) {
        const allowlisted = data["allowlistedPrivateHosts"].filter(
          (v): v is string => typeof v === "string",
        );
        this.urlGuard.setAllowlistedPrivateHosts(allowlisted);
      }
      if (isRecord(data["quarantinedHosts"])) {
        this.urlGuard.rehydrateQuarantinedHosts(filterStringRecord(data["quarantinedHosts"]));
      }
    } catch {
      // storage.session may be empty on fresh startup.
    }
  }

  private async persistSessionState(): Promise<void> {
    const sessionArea = this.api.storage.session;
    if (!sessionArea) return;
    const lifecycle = this.tabLifecycle.getSessionSnapshot();
    const state: PersistedSessionState = {
      agentTabIds: lifecycle.agentTabIds,
      claimedTabIds: lifecycle.claimedTabIds,
      groupIdByThread: lifecycle.groupIdByThread,
      threadByTabId: lifecycle.threadByTabId,
      expectedGroupByTabId: lifecycle.expectedGroupByTabId,
      pausedTabIds: this.humanYield.getPausedTabIds(),
      mustLookAgainTabIds: this.humanYield.getMustLookAgainTabIds(),
      blockedHosts: this.urlGuard.getBlockedHosts(),
      allowlistedPrivateHosts: this.urlGuard.getAllowlistedPrivateHosts(),
      quarantinedHosts: this.urlGuard.getQuarantinedHosts(),
      profileLabel: this.cachedIdentity?.profileLabel ?? "Profile",
      epoch: this.nativePort.getEpoch(),
    };
    try {
      await sessionArea.set({ [SESSION_STATE_KEY]: state });
    } catch {
      // Ignore transient storage.session write errors.
    }
  }
}

function filterNumberRecord(obj: Record<string, unknown>): Record<string, number> {
  const out: Record<string, number> = {};
  for (const [k, v] of Object.entries(obj)) {
    if (typeof v === "number") out[k] = v;
  }
  return out;
}

function filterStringRecord(obj: Record<string, unknown>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(obj)) {
    if (typeof v === "string") out[k] = v;
  }
  return out;
}

function readString(payload: Record<string, unknown>, key: string, fallback: string): string {
  const val = payload[key];
  return typeof val === "string" && val.length > 0 ? val : fallback;
}

function readOptionalString(payload: Record<string, unknown>, key: string): string | undefined {
  const val = payload[key];
  return typeof val === "string" ? val : undefined;
}

function readRequiredString(payload: Record<string, unknown>, key: string): string {
  const val = payload[key];
  if (typeof val !== "string" || val.length === 0) {
    throw new BridgeOperationError({
      code: "invalid_params",
      message: `Missing required string parameter "${key}".`,
      nothingSent: true,
    });
  }
  return val;
}

function readRequiredNumber(
  payload: Record<string, unknown>,
  primaryKey: string,
  fallbackKey: string,
): number {
  const primary = payload[primaryKey];
  if (typeof primary === "number" && Number.isInteger(primary)) return primary;
  const fallback = payload[fallbackKey];
  if (typeof fallback === "number" && Number.isInteger(fallback)) return fallback;
  throw new BridgeOperationError({
    code: "invalid_params",
    message: `Missing required numeric parameter "${primaryKey}".`,
    nothingSent: true,
  });
}

function isUiMessage(value: unknown): value is UiMessage {
  if (!isRecord(value)) return false;
  const type = value["type"];
  return typeof type === "string" && type.startsWith("goat.ui.");
}

const runtimeApi = getBrowserApi();
if (runtimeApi !== null) {
  const controller = new BridgeController(runtimeApi);
  runtimeApi.runtime.onInstalled.addListener(() => {
    void controller.start();
  });
  runtimeApi.runtime.onStartup.addListener(() => {
    void controller.start();
  });
  void controller.start();
}
