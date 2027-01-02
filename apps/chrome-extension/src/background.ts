// MV3 Service Worker / Event Page bootstrap: cross-browser runtime adapter (Chromium, Firefox 128+,
// Safari Web Extension), watchdog alarm (0.5m), storage.session rehydration, non-blocking orphan
// attachment reconciliation, deferred update reload, DNS-rebinding & private-IP network guard,
// extension origin barrier, vault permission gate, download correlation, and app-mode panel fallback.

import pageScripts from "virtual:goat2-page-scripts";
import { ActiveTabTracker } from "./activeTabTracker.ts";
import { PersistentIdentityStore, type ProfileIdentity } from "./auth.ts";
import {
  buildDebuggerApi,
  buildDownloadsApi,
  buildPanelFallbackApi,
  buildTabLifecycleApi,
} from "./backgroundAdapters.ts";
import {
  handleLifecycleReqHelper,
  handleUiMessageHelper,
  isUiMessage,
  unsupportedDebuggerError,
  withCatalogScript,
  type BridgeRoutesDeps,
} from "./backgroundRoutes.ts";
import {
  SESSION_STATE_KEY,
  buildUiSnapshotHelper,
  persistSessionStateHelper,
  rehydrateSessionStateHelper,
  updateActionBadgeHelper,
  type BridgeStateDeps,
} from "./backgroundState.ts";
import {
  computeAdvertisedCapabilities,
  detectRuntimeCapabilities,
  getBrowserApi,
  type BrowserRuntimeCapabilities,
} from "./browserRuntime.ts";
import { DebuggerManager, ORPHAN_RECONCILE_GRACE_MS } from "./debugger.ts";
import { DownloadGuardManager } from "./downloads.ts";
import { HumanYieldManager } from "./humanYield.ts";
import { KeptPauses } from "./takeoverGuards.ts";
import { NativePortManager } from "./nativePort.ts";
import {
  NetworkNavigationGuard,
  WEB_REQUEST_URL_FILTER_PATTERNS,
} from "./networkGuard.ts";
import { PROTOCOL_VERSION, SCRIPT_CATALOG_CAPABILITY, type CdpCallFrame } from "./protocol.ts";
import { TabLifecycleManager } from "./tabLifecycle.ts";
import { AppModePopupFallbackManager } from "./uiPanelFallback.ts";
import { UrlGuard } from "./urlGuard.ts";
import { VaultPermissionGate } from "./vaultPermissionGate.ts";
import { WsCarrier } from "./wsCarrier.ts";

export { SESSION_STATE_KEY };
export const WATCHDOG_ALARM_NAME = "goat-bridge-watchdog";
export const DEFERRED_RELOAD_ALARM_NAME = "goat-bridge-deferred-reload";

export class BridgeController {
  readonly api: ChromeGlobalApi;
  readonly capabilities: BrowserRuntimeCapabilities;
  readonly urlGuard: UrlGuard;
  readonly networkGuard: NetworkNavigationGuard;
  readonly identityStore: PersistentIdentityStore;
  readonly vaultGate: VaultPermissionGate;
  readonly panelFallback: AppModePopupFallbackManager;
  readonly humanYield: HumanYieldManager;
  readonly debuggerManager: DebuggerManager;
  readonly tabLifecycle: TabLifecycleManager;
  readonly downloadGuard: DownloadGuardManager;
  readonly nativePort: NativePortManager;
  readonly wsCarrier: WsCarrier;

  private updatePending = false;
  private readonly keptPauses: KeptPauses;
  /** False until the tabs a worker before this one left attached have been looked through. */
  private knowsAttachedTabs = false;
  private cachedIdentity: ProfileIdentity | null = null;
  private cachedFileSchemeAllowed = false;
  private readonly activeTabTracker: ActiveTabTracker;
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
    this.keptPauses = new KeptPauses(resolvedApi.storage.local);
    this.vaultGate = new VaultPermissionGate();
    this.panelFallback = new AppModePopupFallbackManager(buildPanelFallbackApi(resolvedApi));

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
        this.vaultGate.revokeForTab(frame.tabId);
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
        await this.debuggerManager.releaseAgentControl(tabId);
      },
      sendIsolatedEval: (...args) => this.debuggerManager.evaluateInIsolatedWorld(...args),
    });

    this.debuggerManager = new DebuggerManager(
      this.humanYield.releasingInputOnDetach(buildDebuggerApi(resolvedApi, isAllowedFileScheme,
        (tabId) =>
          this.tabLifecycle.getTrackedTabIds().has(tabId) ||
          this.debuggerManager.isPassiveMirrored(tabId),
        (tabId) => this.humanYield.isPaused(tabId),
      )),
      this.urlGuard,
      this.humanYield,
      {
        emitCdpEvent: (frame) => this.nativePort.sendFrame(frame),
        emitCdpDetach: (frame) => this.nativePort.sendFrame(frame),
        emitHumanYield: (frame) => this.nativePort.sendFrame(frame),
        emitTabRemoved: (frame) => this.nativePort.sendFrame(frame),
        onAttachedTabsChanged: () => {
          this.updateActionBadge();
          this.maybeApplyDeferredUpdateReload();
        },
        onUserCanceledChanged: () => {
          void this.persistSessionState();
          this.updateActionBadge();
        },
        onWithheldTabsChanged: () => {
          void this.persistSessionState();
        },
        onDownloadWillBegin: (info) => {
          this.downloadGuard.recordCdpDownloadWillBegin(info);
        },
        onCdpNetworkInspect: (tabId, method, params) => {
          return this.networkGuard.handleCdpEvent(tabId, method, params) !== null;
        },
      },
      undefined,
      this.vaultGate,
    );

    this.tabLifecycle = new TabLifecycleManager(
      buildTabLifecycleApi(resolvedApi, isAllowedFileScheme),
      this.urlGuard,
      {
        emitTabUpdated: (frame) => this.nativePort.sendFrame(frame),
        emitTabRemoved: (frame) => {
          this.debuggerManager.clearTab(frame.tabId);
          this.humanYield.clearTab(frame.tabId);
          this.nativePort.sendFrame(frame);
        },
        onTabDraggedOut: async (tabId) => {
          await this.humanYield.triggerYield(tabId, "tab_dragged_out");
        },
        isHeldByPerson: (tabId) => this.humanYield.isHeldByPerson(tabId),
        onSessionStateChanged: () => {
          void this.persistSessionState();
        },
      },
    );

    this.downloadGuard = new DownloadGuardManager(
      buildDownloadsApi(resolvedApi, this.capabilities),
      (frame) => this.nativePort.sendFrame(frame),
    );

    this.wsCarrier = new WsCarrier({
      storage: resolvedApi.storage.local,
      getExtensionId: () => resolvedApi.runtime.id,
      reconnect: () => this.nativePort.reconnectNow(),
      isIdle: () => this.isIdle(),
    });
    this.nativePort = new NativePortManager(
      {
        connectNative: (hostName) => this.wsCarrier.connect() ?? resolvedApi.runtime.connectNative(hostName),
        getExtensionId: () => resolvedApi.runtime.id,
        getExtensionVersion: () => resolvedApi.runtime.getManifest().version,
        getUserAgent: () => (typeof navigator !== "undefined" ? navigator.userAgent : ""),
        getCapabilities: () => [
          ...computeAdvertisedCapabilities(this.capabilities),
          ...(this.capabilities.hasDebugger ? [SCRIPT_CATALOG_CAPABILITY] : []),
        ],
        getFileSchemeAccess: () => (this.capabilities.hasAllowedFileSchemeAccess ? this.cachedFileSchemeAllowed : undefined),
        identityStore: this.identityStore,
      },
      {
        onLifecycleReq: (req) => handleLifecycleReqHelper(this.routesDeps(), req),
        onCdpCall: (req, effectiveBudgetMs) => this.handleCdpCall(req, effectiveBudgetMs),
        getAttachedTabIds: () => this.debuggerManager.getAttachedTabIds(),
        onStatusChange: () => this.updateActionBadge(),
        onAuthenticated: () => {
          void this.persistSessionState();
          this.updateActionBadge();
        },
        onDisconnected: () => {
          this.debuggerManager.dropHostCommands();
          void this.debuggerManager.stopPassivePreview();
          this.activeTabTracker.reset();
          this.vaultGate.revokeAll();
          this.downloadGuard.disarmAll();
          void this.tabLifecycle.handleHostGone();
          this.updateActionBadge();
        },
      },
    );

    this.activeTabTracker = new ActiveTabTracker({
      api: resolvedApi,
      urlGuard: this.urlGuard,
      debuggerManager: this.debuggerManager,
      tabLifecycle: this.tabLifecycle,
      nativePort: this.nativePort,
      isFileSchemeAllowed: () => this.cachedFileSchemeAllowed,
    });
  }

  async startWithBrowser(): Promise<void> {
    await this.start();
    await this.readyPromise;
    this.keptPauses.drop(this);
  }

  async start(): Promise<void> {
    if (this.started) return;
    this.started = true;

    this.registerBrowserListeners();
    try {
      await rehydrateSessionStateHelper(this.stateDeps());
      this.cachedIdentity = await this.identityStore.loadOrCreate();
      await this.wsCarrier.load();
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

    const reconciled = this.capabilities.hasDebugger
      ? this.debuggerManager.reconcileOrphanAttachments(
          this.tabLifecycle.getTrackedTabIds(),
          () => this.nativePort.isAuthenticated(),
          ORPHAN_RECONCILE_GRACE_MS,
        )
      : Promise.resolve();
    void reconciled.finally(() => {
      this.knowsAttachedTabs = true;
      this.maybeApplyDeferredUpdateReload();
    });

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
        await this.debuggerManager.handleTabUrlChanged(tabId, tab);
        this.networkGuard.handleTabUpdated(tabId, changeInfo, tab, allowFile);
        this.tabLifecycle.handleTabUpdated(tabId, changeInfo, tab);
        await this.activeTabTracker.onTabUpdated(tabId, tab, allowFile);
      });
    });

    api.tabs.onRemoved.addListener((tabId) => {
      void this.readyPromise.then(() => {
        this.debuggerManager.clearTab(tabId);
        this.humanYield.clearTab(tabId);
        this.tabLifecycle.handleTabRemoved(tabId);
        this.downloadGuard.disarmTab(tabId);
      });
    });

    api.windows.onRemoved?.addListener((windowId) => {
      this.panelFallback.handleWindowRemoved(windowId);
    });
    const onWindowsChanged = (): void => {
      void this.readyPromise.then(() => this.tabLifecycle.handleWindowsChanged());
    };
    api.windows.onBoundsChanged?.addListener(onWindowsChanged);
    this.activeTabTracker.bindListeners(this.readyPromise, onWindowsChanged);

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
        // Not before the saved state is back, or saving the flag would write over it.
        void this.readyPromise.then(() => {
          this.updatePending = true;
          if (this.maybeApplyDeferredUpdateReload()) return;
          void this.persistSessionState();
          api.alarms.create(DEFERRED_RELOAD_ALARM_NAME, { periodInMinutes: 1 });
        });
      });
    }

    api.runtime.onMessage.addListener((message, sender, sendResponse) => {
      if (sender.id !== api.runtime.id || !isUiMessage(message)) {
        return undefined;
      }
      void this.readyPromise
        .then(() => handleUiMessageHelper(this.routesDeps(), message))
        .then((res) => sendResponse({ ok: true, data: res }))
        .catch((err: unknown) =>
          sendResponse({ ok: false, error: err instanceof Error ? err.message : String(err) }),
        );
      return true;
    });
  }

  /** No tab is in use, no command runs and nothing is allowed that ends with the connection. */
  private isIdle(): boolean {
    return (
      this.knowsAttachedTabs &&
      !this.debuggerManager.isReattaching() &&
      this.nativePort.getInFlightRpcCount() === 0 &&
      this.debuggerManager.getAttachedTabIds().length === 0 &&
      this.debuggerManager.getUserCanceledTabIds().length === 0 &&
      !this.humanYield.hasAnyPausedTab() &&
      !this.tabLifecycle.isMakingTab() &&
      !this.vaultGate.hasGrants() &&
      this.downloadGuard.activeWindowCount() === 0
    );
  }

  private maybeApplyDeferredUpdateReload(): boolean {
    if (!this.updatePending || !this.isIdle()) return false;
    this.updatePending = false;
    void this.api.alarms.clear(DEFERRED_RELOAD_ALARM_NAME).catch(() => {});
    this.api.runtime.reload();
    return true;
  }

  private async handleCdpCall(
    req: CdpCallFrame,
    effectiveBudgetMs: number,
  ): Promise<Record<string, unknown>> {
    if (!this.capabilities.hasDebugger) {
      throw unsupportedDebuggerError(req.method);
    }
    return this.debuggerManager.sendCommand(
      req.tabId,
      req.method,
      withCatalogScript(pageScripts, req),
      req.sessionId,
      effectiveBudgetMs,
      req,
    );
  }

  private updateActionBadge(): void {
    updateActionBadgeHelper({
      api: this.api,
      nativePort: this.nativePort,
      humanYield: this.humanYield,
    });
  }

  private persistSessionState(): Promise<void> {
    return persistSessionStateHelper(this.stateDeps());
  }

  private stateDeps(): BridgeStateDeps {
    return {
      api: this.api,
      capabilities: this.capabilities,
      urlGuard: this.urlGuard,
      identityStore: this.identityStore,
      humanYield: this.humanYield,
      debuggerManager: this.debuggerManager,
      tabLifecycle: this.tabLifecycle,
      nativePort: this.nativePort,
      wsCarrier: this.wsCarrier,
      getCachedIdentity: () => this.cachedIdentity,
      setCachedIdentity: (identity) => {
        this.cachedIdentity = identity;
      },
      setCachedFileSchemeAllowed: (allowed) => {
        this.cachedFileSchemeAllowed = allowed;
      },
      isUpdatePending: () => this.updatePending,
      keptPauses: this.keptPauses,
      restoreUpdatePending: () => {
        this.updatePending = true;
      },
    };
  }

  private routesDeps(): BridgeRoutesDeps {
    return {
      api: this.api,
      capabilities: this.capabilities,
      urlGuard: this.urlGuard,
      identityStore: this.identityStore,
      humanYield: this.humanYield,
      debuggerManager: this.debuggerManager,
      tabLifecycle: this.tabLifecycle,
      downloadGuard: this.downloadGuard,
      nativePort: this.nativePort,
      wsCarrier: this.wsCarrier,
      vaultGate: this.vaultGate,
      panelFallback: this.panelFallback,
      persistSessionState: () => this.persistSessionState(),
      buildUiSnapshot: () => buildUiSnapshotHelper(this.stateDeps()),
      setCachedIdentity: (identity) => {
        this.cachedIdentity = identity;
      },
      setPreviewFollowActive: (enabled) => this.activeTabTracker.setFollowActive(enabled),
    };
  }
}

const runtimeApi = getBrowserApi();
if (runtimeApi !== null) {
  const controller = new BridgeController(runtimeApi);
  runtimeApi.runtime.onInstalled.addListener(() => {
    void controller.start();
  });
  runtimeApi.runtime.onStartup.addListener(() => void controller.startWithBrowser());
  void controller.start();
}
