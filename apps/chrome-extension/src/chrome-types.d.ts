// Strict minimal Chrome 125+ Manifest V3 API declarations for GOAT Browser Bridge.
// Zero `any` types; covers only the exact APIs used by the 6-permission + 2-optional-permission manifest.

// Chrome 125+ flat DebuggerSession target (tabId + optional child sessionId for OOPIF).
interface ChromeDebuggee {
  readonly tabId?: number;
  readonly extensionId?: string;
  readonly targetId?: string;
  readonly sessionId?: string;
}

type ChromeDebuggerDetachReason =
  | "canceled_by_user"
  | "replaced_with_devtools"
  | "target_closed";

interface ChromeDebuggerTargetInfo {
  readonly id: string;
  readonly type: string;
  readonly attached: boolean;
  readonly tabId?: number;
  readonly extensionId?: string;
  readonly title: string;
  readonly url: string;
}

type ChromeDebuggerListener = (source: ChromeDebuggee, method: string, params?: Record<string, unknown>) => void;

interface ChromeDebuggerNamespace {
  attach(target: ChromeDebuggee, requiredVersion: string): Promise<void>;
  detach(target: ChromeDebuggee): Promise<void>;
  sendCommand(
    target: ChromeDebuggee,
    method: string,
    commandParams?: Record<string, unknown>,
  ): Promise<Record<string, unknown> | undefined>;
  getTargets(): Promise<ChromeDebuggerTargetInfo[]>;
  readonly onEvent: {
    addListener(callback: ChromeDebuggerListener): void;
    removeListener(callback: ChromeDebuggerListener): void;
  };
  readonly onDetach: {
    addListener(callback: (source: ChromeDebuggee, reason: ChromeDebuggerDetachReason) => void): void;
    removeListener(
      callback: (source: ChromeDebuggee, reason: ChromeDebuggerDetachReason) => void,
    ): void;
  };
}

declare namespace chrome {
  namespace runtime {
    interface Manifest {
      readonly version: string;
      readonly name: string;
      readonly permissions?: readonly string[];
      readonly optional_permissions?: readonly string[];
      readonly action?: {
        readonly default_popup?: string;
      };
    }

    interface Port {
      readonly name: string;
      readonly sender?: MessageSender;
      postMessage(message: unknown): void;
      disconnect(): void;
      readonly onMessage: {
        addListener(callback: (message: unknown) => void): void;
        removeListener(callback: (message: unknown) => void): void;
      };
      readonly onDisconnect: {
        addListener(callback: () => void): void;
        removeListener(callback: () => void): void;
      };
    }

    interface MessageSender {
      readonly id?: string;
      readonly url?: string;
      readonly tab?: tabs.Tab;
    }

    interface UpdateAvailableDetails {
      readonly version: string;
    }
  }

  namespace tabs {
    interface Tab {
      readonly id?: number;
      readonly windowId: number;
      readonly url?: string;
      readonly pendingUrl?: string;
      readonly title?: string;
      readonly active: boolean;
      readonly pinned: boolean;
      readonly incognito: boolean;
      readonly discarded?: boolean;
      readonly lastAccessed?: number;
      readonly openerTabId?: number;
      readonly status?: string;
      readonly groupId?: number;
    }

    interface TabChangeInfo {
      readonly status?: string;
      readonly url?: string;
      readonly title?: string;
      readonly pinned?: boolean;
      readonly discarded?: boolean;
      readonly groupId?: number;
    }

    interface QueryInfo {
      readonly active?: boolean;
      readonly lastFocusedWindow?: boolean;
      readonly windowId?: number;
      readonly groupId?: number;
    }

    interface CreateProperties {
      readonly url?: string;
      readonly active?: boolean;
      readonly windowId?: number;
    }

    interface GroupOptions {
      readonly groupId?: number;
      readonly tabIds: number | number[];
      readonly createProperties?: { readonly windowId?: number };
    }
  }

  namespace tabGroups {
    type ColorEnum =
      | "grey"
      | "blue"
      | "red"
      | "yellow"
      | "green"
      | "pink"
      | "purple"
      | "cyan"
      | "orange";

    interface TabGroup {
      readonly id: number;
      readonly windowId: number;
      readonly title?: string;
      readonly color: ColorEnum;
      readonly collapsed: boolean;
    }

    interface UpdateProperties {
      readonly title?: string;
      readonly color?: ColorEnum;
      readonly collapsed?: boolean;
    }

    interface QueryInfo {
      readonly title?: string;
      readonly windowId?: number;
    }
  }

  namespace windows {
    type WindowState = "normal" | "minimized" | "maximized" | "fullscreen" | "locked-fullscreen";
    type WindowType = "normal" | "popup" | "panel" | "app" | "devtools";

    interface Window {
      readonly id?: number;
      readonly focused: boolean;
      readonly incognito: boolean;
      readonly state?: WindowState;
      readonly type?: WindowType;
    }

    interface CreateData {
      readonly url?: string | string[];
      readonly type?: WindowType;
      readonly width?: number;
      readonly height?: number;
      readonly focused?: boolean;
    }

    interface UpdateInfo {
      readonly focused?: boolean;
      readonly state?: WindowState;
    }
  }

  namespace storage {
    interface StorageArea {
      get(keys?: string | string[] | null): Promise<Record<string, unknown>>;
      set(items: Record<string, unknown>): Promise<void>;
      remove(keys: string | string[]): Promise<void>;
    }
  }

  namespace alarms {
    interface Alarm {
      readonly name: string;
      readonly scheduledTime: number;
      readonly periodInMinutes?: number;
    }

    interface AlarmCreateInfo {
      readonly delayInMinutes?: number;
      readonly periodInMinutes?: number;
    }
  }

  namespace permissions {
    interface Permissions {
      readonly permissions?: string[];
      readonly origins?: string[];
    }
  }

  namespace downloads {
    type ConflictAction = "uniquify" | "overwrite" | "prompt";

    interface DownloadItem {
      readonly id: number;
      readonly url: string;
      readonly finalUrl?: string;
      readonly filename: string;
      readonly mime?: string;
      readonly totalBytes?: number;
      readonly state?: "in_progress" | "interrupted" | "complete";
    }

    interface FilenameSuggestion {
      readonly filename: string;
      readonly conflictAction?: ConflictAction;
    }

    interface DownloadDelta {
      readonly id: number;
      readonly state?: { readonly current?: string; readonly previous?: string };
      readonly filename?: { readonly current?: string; readonly previous?: string };
      readonly mime?: { readonly current?: string; readonly previous?: string };
      readonly totalBytes?: { readonly current?: number; readonly previous?: number };
    }
  }

  namespace notifications {
    interface NotificationOptions {
      readonly type: "basic";
      readonly iconUrl: string;
      readonly title: string;
      readonly message: string;
    }
  }

  namespace webRequest {
    interface RequestFilter {
      readonly urls: string[];
      readonly types?: string[];
      readonly tabId?: number;
    }

    interface BlockingResponse {
      readonly cancel?: boolean;
    }

    interface WebRequestDetails {
      readonly requestId: string;
      readonly url: string;
      readonly tabId: number;
      readonly frameId?: number;
      readonly type?: string;
      readonly ip?: string;
    }

    interface WebRedirectionResponseDetails extends WebRequestDetails {
      readonly redirectUrl: string;
      readonly statusCode?: number;
    }
  }

  namespace webNavigation {
    interface WebNavigationDetails {
      readonly tabId: number;
      readonly url: string;
      readonly frameId: number;
      readonly parentFrameId?: number;
    }
  }
}

interface ChromeEvent<T> {
  addListener(callback: (event: T) => void): void;
  removeListener(callback: (event: T) => void): void;
}

interface ChromeGlobalApi {
  readonly debugger?: ChromeDebuggerNamespace;
  readonly runtime: {
    readonly id: string;
    readonly lastError: { message?: string } | undefined;
    getManifest(): chrome.runtime.Manifest;
    connect?(connectInfo?: { readonly name?: string }): chrome.runtime.Port;
    connectNative(application: string): chrome.runtime.Port;
    sendMessage(message: unknown): Promise<unknown>;
    openOptionsPage(): Promise<void>;
    getURL?(path: string): string;
    reload(): void;
    readonly onConnect?: {
      addListener(callback: (port: chrome.runtime.Port) => void): void;
      removeListener(callback: (port: chrome.runtime.Port) => void): void;
    };
    readonly onMessage: {
      addListener(
        callback: (
          message: unknown,
          sender: chrome.runtime.MessageSender,
          sendResponse: (response?: unknown) => void,
        ) => boolean | undefined,
      ): void;
      removeListener(
        callback: (
          message: unknown,
          sender: chrome.runtime.MessageSender,
          sendResponse: (response?: unknown) => void,
        ) => boolean | undefined,
      ): void;
    };
    readonly onUpdateAvailable?: {
      addListener(callback: (details: chrome.runtime.UpdateAvailableDetails) => void): void;
      removeListener(callback: (details: chrome.runtime.UpdateAvailableDetails) => void): void;
    };
    readonly onInstalled: {
      addListener(callback: (details: { reason: string }) => void): void;
    };
    readonly onStartup: {
      addListener(callback: () => void): void;
    };
  };
  readonly tabs: {
    readonly TAB_ID_NONE: -1;
    get(tabId: number): Promise<chrome.tabs.Tab>;
    query(queryInfo: chrome.tabs.QueryInfo): Promise<chrome.tabs.Tab[]>;
    update(tabId: number, changes: { active: boolean }): Promise<chrome.tabs.Tab>;
    readonly onCreated: ChromeEvent<chrome.tabs.Tab>;
    readonly onActivated: ChromeEvent<{ tabId: number }>;
    create(createProperties: chrome.tabs.CreateProperties): Promise<chrome.tabs.Tab>;
    remove(tabIds: number | number[]): Promise<void>;
    discard(tabId: number): Promise<chrome.tabs.Tab | undefined>;
    group?(options: chrome.tabs.GroupOptions): Promise<number>;
    ungroup?(tabIds: number | number[]): Promise<void>;
    readonly onUpdated: {
      addListener(callback: (tabId: number, changeInfo: chrome.tabs.TabChangeInfo, tab: chrome.tabs.Tab) => void): void;
      removeListener(callback: (tabId: number, changeInfo: chrome.tabs.TabChangeInfo, tab: chrome.tabs.Tab) => void): void;
    };
    readonly onRemoved: {
      addListener(
        callback: (
          tabId: number,
          removeInfo: { windowId: number; isWindowClosing: boolean },
        ) => void,
      ): void;
      removeListener(
        callback: (
          tabId: number,
          removeInfo: { windowId: number; isWindowClosing: boolean },
        ) => void,
      ): void;
    };
  };
  readonly tabGroups?: {
    readonly TAB_GROUP_ID_NONE: -1;
    get(groupId: number): Promise<chrome.tabGroups.TabGroup>;
    query(queryInfo: chrome.tabGroups.QueryInfo): Promise<chrome.tabGroups.TabGroup[]>;
    update(
      groupId: number,
      updateProperties: chrome.tabGroups.UpdateProperties,
    ): Promise<chrome.tabGroups.TabGroup>;
  };
  readonly windows: {
    get(windowId: number): Promise<chrome.windows.Window>;
    getLastFocused(): Promise<chrome.windows.Window>;
    readonly onFocusChanged: ChromeEvent<number>;
    create?(createData: chrome.windows.CreateData): Promise<chrome.windows.Window>;
    update?(windowId: number, updateInfo: chrome.windows.UpdateInfo): Promise<chrome.windows.Window>;
    readonly onRemoved?: {
      addListener(callback: (windowId: number) => void): void;
      removeListener(callback: (windowId: number) => void): void;
    };
    readonly onBoundsChanged?: {
      addListener(callback: (window: chrome.windows.Window) => void): void;
      removeListener(callback: (window: chrome.windows.Window) => void): void;
    };
    readonly onFocusChanged?: {
      addListener(callback: (windowId: number) => void): void;
      removeListener(callback: (windowId: number) => void): void;
    };
  };
  readonly sidePanel?: {
    open?(options: { readonly windowId?: number; readonly tabId?: number }): Promise<void>;
  };
  readonly scripting?: {
    executeScript<Args extends unknown[], Result>(injection: {
      readonly target: { readonly tabId: number; readonly allFrames?: boolean };
      readonly func: (...args: Args) => Result;
      readonly args?: Args;
    }): Promise<Array<{ readonly result?: Result }>>;
  };
  readonly storage: {
    readonly local: chrome.storage.StorageArea;
    readonly session?: chrome.storage.StorageArea;
  };
  readonly alarms: {
    create(name: string, alarmInfo: chrome.alarms.AlarmCreateInfo): Promise<void> | void;
    clear(name: string): Promise<boolean>;
    readonly onAlarm: {
      addListener(callback: (alarm: chrome.alarms.Alarm) => void): void;
      removeListener(callback: (alarm: chrome.alarms.Alarm) => void): void;
    };
  };
  readonly permissions: {
    contains(permissions: chrome.permissions.Permissions): Promise<boolean>;
    request(permissions: chrome.permissions.Permissions): Promise<boolean>;
    remove(permissions: chrome.permissions.Permissions): Promise<boolean>;
  };
  readonly downloads?: {
    cancel(downloadId: number): Promise<void>;
    readonly onDeterminingFilename?: {
      addListener(
        callback: (
          downloadItem: chrome.downloads.DownloadItem,
          suggest: (suggestion?: chrome.downloads.FilenameSuggestion) => void,
        ) => boolean | undefined,
      ): void;
      removeListener(
        callback: (
          downloadItem: chrome.downloads.DownloadItem,
          suggest: (suggestion?: chrome.downloads.FilenameSuggestion) => void,
        ) => boolean | undefined,
      ): void;
    };
    readonly onCreated?: {
      addListener(callback: (downloadItem: chrome.downloads.DownloadItem) => void): void;
      removeListener(callback: (downloadItem: chrome.downloads.DownloadItem) => void): void;
    };
    readonly onChanged: {
      addListener(callback: (downloadDelta: chrome.downloads.DownloadDelta) => void): void;
      removeListener(callback: (downloadDelta: chrome.downloads.DownloadDelta) => void): void;
    };
  };
  readonly notifications?: {
    create(notificationId: string, options: chrome.notifications.NotificationOptions): Promise<string> | void;
  };
  readonly webRequest?: {
    readonly onBeforeRequest: {
      addListener(
        callback: (
          details: chrome.webRequest.WebRequestDetails,
        ) => chrome.webRequest.BlockingResponse | undefined,
        filter: chrome.webRequest.RequestFilter,
        extraInfoSpec?: string[],
      ): void;
      removeListener(
        callback: (
          details: chrome.webRequest.WebRequestDetails,
        ) => chrome.webRequest.BlockingResponse | undefined,
      ): void;
    };
    readonly onBeforeRedirect: {
      addListener(
        callback: (details: chrome.webRequest.WebRedirectionResponseDetails) => void,
        filter: chrome.webRequest.RequestFilter,
      ): void;
      removeListener(
        callback: (details: chrome.webRequest.WebRedirectionResponseDetails) => void,
      ): void;
    };
    readonly onResponseStarted: {
      addListener(
        callback: (details: chrome.webRequest.WebRequestDetails) => void,
        filter: chrome.webRequest.RequestFilter,
      ): void;
      removeListener(callback: (details: chrome.webRequest.WebRequestDetails) => void): void;
    };
  };
  readonly webNavigation?: {
    readonly onBeforeNavigate: {
      addListener(callback: (details: chrome.webNavigation.WebNavigationDetails) => void): void;
      removeListener(callback: (details: chrome.webNavigation.WebNavigationDetails) => void): void;
    };
    readonly onCommitted: {
      addListener(callback: (details: chrome.webNavigation.WebNavigationDetails) => void): void;
      removeListener(callback: (details: chrome.webNavigation.WebNavigationDetails) => void): void;
    };
  };
  readonly extension?: {
    isAllowedFileSchemeAccess?(): Promise<boolean>;
  };
  readonly action: {
    setBadgeText(details: { text: string }): Promise<void> | void;
    setBadgeBackgroundColor(details: { color: string }): Promise<void> | void;
    setTitle(details: { title: string }): Promise<void> | void;
  };
}

declare const chrome: ChromeGlobalApi;

declare module "virtual:goat2-page-scripts" {
  const catalog: import("@goat2/browser-core/scriptCatalog").ScriptCatalog;
  export default catalog;
}
