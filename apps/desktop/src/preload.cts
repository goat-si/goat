// Hands the renderer what it needs to reach the host directly (owner contract 2026-11-28):
// window.goat2Host = { wsUrl, token, build, getHostEndpoint, onHostEndpointChanged }. wsUrl and token are the endpoint
// when the page loaded; null until the host is ready (the window loads at once and is never reloaded for the host,
// P4-A). getHostEndpoint() answers the current {wsUrl, token} and onHostEndpointChanged(cb) tells of every change
// (host ready, new server start, host gone), from main's goat2:host-endpoint-changed. All are null and nothing is
// ever delivered for a page main does not trust. build = { commit, branch, builtAt, dirty } of this app, shown in the
// Dev top bar (owner 2026-11-28).
// window.goat2Desktop (P5-N notifications): the platform, revealWindow() for a notification click and
// setNotificationBadge({count, image}) for the dock / taskbar badge (v1 desktopBridge.revealWindow / setNotificationBadge,
// apps/desktop/src/preload.ts:155-156,196 @ 916b5ccc1b2). GOAT 2 never sets window.desktopBridge (lifted v1 code would
// take its desktop paths), so these live under their own name.
// window.goat2Desktop.preview (lane P3-B): the built-in browser, v1 DesktopPreviewBridge's slice-1, 2a and 2b subset
// with v1's names, payloads and channels (preload.ts:545-716 incl. captureScreenshot / revealArtifact /
// copyArtifactToClipboard :633-638, the recording block :645-675 without onFrame, contracts ipc.ts:1256-1325 @
// 916b5ccc1b2) plus GOAT 2's recording.onPrivate (shared contract with the web half, 2026-11-29). Only a page main
// trusts gets it (main answered goat2:host-info with a build), the same rule as goat2Host; main refuses every
// other sender as well (preview/ipc.ts).
const { contextBridge, ipcRenderer, webFrame, webUtils } = require("electron") as typeof import("electron");
import type {
  AvailableEditorsSnapshot, ConfirmUpdateWorkspaceResult, DesktopLoginItemState, DesktopPasskeyStateSnapshot,
  DesktopPreviewAnnotationCapturedEvent, DesktopPreviewAnnotationStartOptions, DesktopPreviewAnnotationThemeMode,
  DesktopPreviewBridge, DesktopPreviewClearDataInput, DesktopPreviewDownloadRecord, DesktopPreviewFindInput,
  DesktopPreviewFindResult, DesktopPreviewOpenLinkEvent, DesktopPreviewPermissionRequest,
  DesktopPreviewPermissionResponseDecision, DesktopPreviewPermissionSettledEvent, DesktopPreviewPickStateEvent,
  DesktopPreviewPromptRequest, DesktopPreviewPromptResponse, DesktopPreviewPromptSettledEvent,
  DesktopPreviewRecordingInputEvent, DesktopPreviewRecordingPrivateEvent, DesktopPreviewTabState,
  DesktopRendererDeepLink, DesktopSnapShotEvent, DesktopSnapShotSettingsPatch, DesktopSnapShotState,
  DesktopUpdateChannel, DesktopUpdateInstallRequest, DesktopUpdateState, MacSnapShotIpcResult, MacSnapShotOptions,
  OpenInEditorInput, PowerSaveBlockMode, RestartHostResult, StageModeTilingPreset, StageModeTilingState, StealthClipboardWriteRequest,
  StealthClipboardWriteResult, ThreadPopoutOpenResult, ThreadPopoutRef, ThreadPopoutRequest, UpdateActionResult,
} from "./preloadTypes.ts";

interface Goat2Build {
  readonly commit: string;
  readonly branch: string;
  /** ISO time of the packaged build; null when running unpackaged. */
  readonly builtAt: string | null;
  readonly dirty: boolean;
}
const info = ipcRenderer.sendSync("goat2:host-info") as {
  wsUrl: string | null;
  token: string | null;
  status?: unknown;
  build: Goat2Build | null;
  /** The window's native full screen when the page loads (a reload in full screen paints without the traffic lights). */
  windowFullscreen?: unknown;
};
type DesktopNotificationShow = { id: string; title: string; body?: string; silent?: boolean; requireInteraction?: boolean; threadId: string; ask?: boolean };

interface Goat2HostEndpoint {
  readonly wsUrl: string | null;
  readonly token: string | null;
  /** pending: the host is starting; ready: wsUrl and token are set; down: the host is not coming by itself. */
  readonly status: "pending" | "ready" | "down";
  readonly serviceVersion?: string;
  readonly reason?: string; readonly reasonKind?: "port_busy"; readonly port?: number; // #5624: a cause the page names (app/hostEndpoint.ts)
}
const NO_ENDPOINT: Goat2HostEndpoint = Object.freeze({ wsUrl: null, token: null, status: "pending" });
/** Main trusts this page: it answered goat2:host-info with a build. A refused page never holds an endpoint. */
const hostTrusted = info.build !== null;
const endpointOf = (value: unknown): Goat2HostEndpoint => {
  if (typeof value !== "object" || value === null) return NO_ENDPOINT;
  const { wsUrl, token, status, serviceVersion, reason, reasonKind, port } = value as { wsUrl?: unknown; token?: unknown; status?: unknown; serviceVersion?: unknown; reason?: unknown; reasonKind?: unknown; port?: unknown };
  // Authenticated endpoint only: an address without its token is no endpoint.
  if (typeof wsUrl === "string" && wsUrl.length > 0 && typeof token === "string" && token.length > 0) {
    return Object.freeze({ wsUrl, token, status: "ready", ...(typeof serviceVersion === "string" ? { serviceVersion } : {}) });
  }
  const safeReason = typeof reason === "string" && reason.trim().length > 0 ? reason.trim().slice(0, 240) : undefined;
  return status === "down" ? Object.freeze({ wsUrl: null, token: null, status: "down", ...(safeReason ? { reason: safeReason } : {}), ...(reasonKind === "port_busy" && typeof port === "number" && Number.isInteger(port) && port >= 1 && port <= 65_535 ? { reasonKind: "port_busy" as const, port } : {}) }) : NO_ENDPOINT;
};
let hostEndpoint: Goat2HostEndpoint = hostTrusted ? endpointOf(info) : NO_ENDPOINT;
const hostEndpointListeners = new Set<(endpoint: Goat2HostEndpoint) => void>();
if (hostTrusted) {
  ipcRenderer.on("goat2:host-endpoint-changed", (_event: unknown, value: unknown) => {
    const next = endpointOf(value);
    if (next.wsUrl === hostEndpoint.wsUrl && next.token === hostEndpoint.token && next.status === hostEndpoint.status && next.serviceVersion === hostEndpoint.serviceVersion && next.reason === hostEndpoint.reason && next.reasonKind === hostEndpoint.reasonKind && next.port === hostEndpoint.port) return;
    // An empty push (host gone, restarting) clears the cached endpoint at once.
    hostEndpoint = next;
    for (const listener of [...hostEndpointListeners]) {
      try {
        listener(next);
      } catch {
        // One listener's failure never keeps the endpoint from the others.
      }
    }
  });
}
contextBridge.exposeInMainWorld(
  "goat2Host",
  Object.freeze({
    wsUrl: hostEndpoint.wsUrl,
    token: hostEndpoint.token,
    build: info.build === null ? null : Object.freeze({ ...info.build }),
    getHostEndpoint: (): Goat2HostEndpoint => hostEndpoint,
    onHostEndpointChanged: (listener: unknown): (() => void) => {
      if (typeof listener !== "function" || !hostTrusted) return () => undefined;
      const wrapped = (endpoint: Goat2HostEndpoint) => (listener as (endpoint: Goat2HostEndpoint) => void)(endpoint);
      hostEndpointListeners.add(wrapped);
      return () => {
        hostEndpointListeners.delete(wrapped);
      };
    },
  }),
);

// v1 apps/desktop/src/ipc/channels.ts values; a sandboxed preload cannot import preview/channels.ts, so
// preview/preloadChannels.test.ts keeps these equal to it.
const MENU_ACTION_CHANNEL = "desktop:menu-action";
const PREVIEW_CHANNELS = {
  PREVIEW_SET_FORWARDED_SHORTCUTS_CHANNEL: "desktop:preview-set-forwarded-shortcuts",
  PREVIEW_CREATE_TAB_CHANNEL: "desktop:preview-create-tab",
  PREVIEW_CLOSE_TAB_CHANNEL: "desktop:preview-close-tab",
  PREVIEW_RESERVE_IDLE_CHANNEL: "desktop:preview-reserve-idle",
  PREVIEW_BEGIN_IDLE_CHANNEL: "desktop:preview-begin-idle",
  PREVIEW_REQUEST_CANCEL_IDLE_CHANNEL: "desktop:preview-request-cancel-idle",
  PREVIEW_FINISH_IDLE_CHANNEL: "desktop:preview-finish-idle",
  PREVIEW_CANCEL_IDLE_CHANNEL: "desktop:preview-cancel-idle",
  PREVIEW_CAPTURE_IDLE_POSTER_CHANNEL: "desktop:preview-capture-idle-poster",
  PREVIEW_REGISTER_WEBVIEW_CHANNEL: "desktop:preview-register-webview",
  PREVIEW_NAVIGATE_CHANNEL: "desktop:preview-navigate",
  PREVIEW_GO_BACK_CHANNEL: "desktop:preview-go-back",
  PREVIEW_GO_FORWARD_CHANNEL: "desktop:preview-go-forward",
  PREVIEW_REFRESH_CHANNEL: "desktop:preview-refresh",
  PREVIEW_STOP_LOADING_CHANNEL: "desktop:preview-stop-loading",
  PREVIEW_ZOOM_IN_CHANNEL: "desktop:preview-zoom-in",
  PREVIEW_ZOOM_OUT_CHANNEL: "desktop:preview-zoom-out",
  PREVIEW_RESET_ZOOM_CHANNEL: "desktop:preview-reset-zoom",
  PREVIEW_SET_ZOOM_FACTOR_CHANNEL: "desktop:preview-set-zoom-factor",
  PREVIEW_HARD_RELOAD_CHANNEL: "desktop:preview-hard-reload",
  PREVIEW_SET_AUDIO_MUTED_CHANNEL: "desktop:preview-set-audio-muted",
  PREVIEW_SET_COLOR_SCHEME_CHANNEL: "desktop:preview-set-color-scheme",
  PREVIEW_SET_EXPLICIT_HUMAN_TAKEOVER_CHANNEL: "desktop:preview-set-explicit-human-takeover",
  PREVIEW_OPEN_DEVTOOLS_CHANNEL: "desktop:preview-open-devtools",
  PREVIEW_GET_CONFIG_CHANNEL: "desktop:preview-get-config",
  PREVIEW_STATE_CHANGE_CHANNEL: "desktop:preview-state-change",
  PREVIEW_OPEN_LINK_CHANNEL: "desktop:preview-open-link",
  PREVIEW_AGENT_TAB_CHANNEL: "desktop:preview-agent-tab",
  PREVIEW_AGENT_TAB_READY_CHANNEL: "desktop:preview-agent-tab-ready",
  PREVIEW_CAPTURE_SCREENSHOT_CHANNEL: "desktop:preview-capture-screenshot",
  PREVIEW_REVEAL_ARTIFACT_CHANNEL: "desktop:preview-reveal-artifact",
  PREVIEW_COPY_ARTIFACT_CHANNEL: "desktop:preview-copy-artifact",
  PREVIEW_RECORDING_START_CHANNEL: "desktop:preview-recording-start",
  PREVIEW_RECORDING_STOP_CHANNEL: "desktop:preview-recording-stop",
  PREVIEW_RECORDING_SAVE_CHANNEL: "desktop:preview-recording-save",
  PREVIEW_RECORDING_INPUT_CHANNEL: "desktop:preview-recording-input",
  PREVIEW_RECORDING_PRIVATE_CHANNEL: "desktop:preview-recording-private",
  PREVIEW_CREATE_LOCAL_FILE_URL_CHANNEL: "desktop:preview-create-local-file-url",
  PREVIEW_PERMISSION_REQUEST_CHANNEL: "desktop:preview-permission-request",
  PREVIEW_PERMISSION_SETTLED_CHANNEL: "desktop:preview-permission-settled",
  PREVIEW_PERMISSION_RESPOND_CHANNEL: "desktop:preview-permission-respond",
  PREVIEW_PERMISSION_LIST_CHANNEL: "desktop:preview-permission-list",
  PREVIEW_PERMISSION_DOCK_READY_CHANNEL: "desktop:preview-permission-dock-ready",
  PREVIEW_FIND_IN_PAGE_CHANNEL: "desktop:preview-find-in-page",
  PREVIEW_STOP_FIND_IN_PAGE_CHANNEL: "desktop:preview-stop-find-in-page",
  PREVIEW_FIND_RESULT_CHANNEL: "desktop:preview-find-result",
  PREVIEW_START_PICK_CHANNEL: "desktop:preview-start-pick",
  PREVIEW_CANCEL_PICK_CHANNEL: "desktop:preview-cancel-pick",
  PREVIEW_SET_ANNOTATION_THEME_CHANNEL: "desktop:preview-set-annotation-theme",
  PREVIEW_SET_ANNOTATION_SEND_ENABLED_CHANNEL: "desktop:preview-set-annotation-send-enabled",
  PREVIEW_ANNOTATION_CAPTURED_CHANNEL: "desktop:preview-annotation-captured",
  PREVIEW_PICK_STATE_CHANNEL: "desktop:preview-pick-state",
  PREVIEW_CLEAR_COOKIES_CHANNEL: "desktop:preview-clear-cookies",
  PREVIEW_SET_COOKIES_CHANNEL: "desktop:preview-set-cookies",
  PREVIEW_CLEAR_CACHE_CHANNEL: "desktop:preview-clear-cache",
  PREVIEW_CERT_TRUST_LIST_CHANNEL: "desktop:preview-cert-trust-list",
  PREVIEW_CERT_TRUST_REVOKE_CHANNEL: "desktop:preview-cert-trust-revoke",
  PREVIEW_CERT_TRUST_REVOKE_ALL_CHANNEL: "desktop:preview-cert-trust-revoke-all",
  PREVIEW_DOWNLOADS_LIST_CHANNEL: "desktop:preview-downloads-list",
  PREVIEW_DOWNLOAD_CANCEL_CHANNEL: "desktop:preview-download-cancel",
  PREVIEW_DOWNLOAD_UPDATE_CHANNEL: "desktop:preview-download-update",
  PREVIEW_PROMPT_REQUEST_CHANNEL: "desktop:preview-prompt-request",
  PREVIEW_PROMPT_SETTLED_CHANNEL: "desktop:preview-prompt-settled",
  PREVIEW_PROMPT_RESPOND_CHANNEL: "desktop:preview-prompt-respond",
  PREVIEW_PROMPT_LIST_CHANNEL: "desktop:preview-prompt-list",
  PREVIEW_PROMPT_READY_CHANNEL: "desktop:preview-prompt-ready",
} as const;
const C = PREVIEW_CHANNELS;

let agentTabListenerCount = 0;
let permissionRequestListenerCount = 0;
let promptRequestListenerCount = 0;

const preview: DesktopPreviewBridge = Object.freeze({
  setForwardedShortcuts: (shortcuts) => ipcRenderer.invoke(C.PREVIEW_SET_FORWARDED_SHORTCUTS_CHANNEL, shortcuts),
  createTab: (tabId, defaults) =>
    ipcRenderer.invoke(C.PREVIEW_CREATE_TAB_CHANNEL, {
      tabId,
      zoomFactor: defaults?.zoomFactor,
      colorScheme: defaults?.colorScheme,
    }),
  closeTab: (tabId) => ipcRenderer.invoke(C.PREVIEW_CLOSE_TAB_CHANNEL, { tabId }),
  reserveIdleTabClose: (tabId, guest, version) => ipcRenderer.invoke(C.PREVIEW_RESERVE_IDLE_CHANNEL, { tabId, guest, version }),
  beginIdleTabCleanup: (tabId, id, version) => ipcRenderer.invoke(C.PREVIEW_BEGIN_IDLE_CHANNEL, { tabId, id, version }),
  requestIdleTabCloseCancel: (tabId, id, version) => ipcRenderer.invoke(C.PREVIEW_REQUEST_CANCEL_IDLE_CHANNEL, { tabId, id, version }),
  finishIdleTabClose: (tabId, id, version) => ipcRenderer.invoke(C.PREVIEW_FINISH_IDLE_CHANNEL, { tabId, id, version }),
  cancelIdleTabClose: (tabId, id, version) => ipcRenderer.invoke(C.PREVIEW_CANCEL_IDLE_CHANNEL, { tabId, id, version }),
  captureIdleTabPoster: (tabId, id, version) => ipcRenderer.invoke(C.PREVIEW_CAPTURE_IDLE_POSTER_CHANNEL, { tabId, id, version }),
  registerWebview: (tabId, webContentsId, reportCaptureDraw) =>
    ipcRenderer.invoke(C.PREVIEW_REGISTER_WEBVIEW_CHANNEL, {
      tabId,
      webContentsId,
      ...(reportCaptureDraw === true ? { reportCaptureDraw } : {}),
    }),
  navigate: (tabId, url) => ipcRenderer.invoke(C.PREVIEW_NAVIGATE_CHANNEL, { tabId, url }),
  goBack: (tabId) => ipcRenderer.invoke(C.PREVIEW_GO_BACK_CHANNEL, { tabId }),
  goForward: (tabId) => ipcRenderer.invoke(C.PREVIEW_GO_FORWARD_CHANNEL, { tabId }),
  refresh: (tabId) => ipcRenderer.invoke(C.PREVIEW_REFRESH_CHANNEL, { tabId }),
  stopLoading: (tabId) => ipcRenderer.invoke(C.PREVIEW_STOP_LOADING_CHANNEL, { tabId }),
  zoomIn: (tabId) => ipcRenderer.invoke(C.PREVIEW_ZOOM_IN_CHANNEL, { tabId }),
  zoomOut: (tabId) => ipcRenderer.invoke(C.PREVIEW_ZOOM_OUT_CHANNEL, { tabId }),
  resetZoom: (tabId) => ipcRenderer.invoke(C.PREVIEW_RESET_ZOOM_CHANNEL, { tabId }),
  setZoomFactor: (tabId, zoomFactor) =>
    ipcRenderer.invoke(C.PREVIEW_SET_ZOOM_FACTOR_CHANNEL, { tabId, zoomFactor }),
  hardReload: (tabId) => ipcRenderer.invoke(C.PREVIEW_HARD_RELOAD_CHANNEL, { tabId }),
  setAudioMuted: (tabId, audioMuted) =>
    ipcRenderer.invoke(C.PREVIEW_SET_AUDIO_MUTED_CHANNEL, { tabId, audioMuted }),
  setColorScheme: (tabId, colorScheme) =>
    ipcRenderer.invoke(C.PREVIEW_SET_COLOR_SCHEME_CHANNEL, { tabId, colorScheme }),
  setExplicitHumanTakeover: (tabId, active) =>
    ipcRenderer.invoke(C.PREVIEW_SET_EXPLICIT_HUMAN_TAKEOVER_CHANNEL, { tabId, active }),
  openDevTools: (tabId) => ipcRenderer.invoke(C.PREVIEW_OPEN_DEVTOOLS_CHANNEL, { tabId }),
  findInPage: (input: DesktopPreviewFindInput) =>
    ipcRenderer.invoke(C.PREVIEW_FIND_IN_PAGE_CHANNEL, {
      tabId: input.tabId,
      text: input.text,
      forward: input.forward,
      newSession: input.newSession,
    }),
  stopFindInPage: (tabId: string) =>
    ipcRenderer.invoke(C.PREVIEW_STOP_FIND_IN_PAGE_CHANNEL, { tabId }),
  onFindResult: (listener: (event: DesktopPreviewFindResult) => void) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, result: unknown) => {
      if (typeof result !== "object" || result === null) return;
      const payload = result as Record<string, unknown>;
      if (
        typeof payload["tabId"] !== "string" ||
        typeof payload["activeMatchOrdinal"] !== "number" ||
        typeof payload["matches"] !== "number"
      ) {
        return;
      }
      listener({
        tabId: payload["tabId"],
        activeMatchOrdinal: payload["activeMatchOrdinal"],
        matches: payload["matches"],
      });
    };
    ipcRenderer.on(C.PREVIEW_FIND_RESULT_CHANNEL, wrappedListener);
    return () => ipcRenderer.removeListener(C.PREVIEW_FIND_RESULT_CHANNEL, wrappedListener);
  },
  getPreviewConfig: (environmentId, profileId, options) =>
    ipcRenderer.invoke(C.PREVIEW_GET_CONFIG_CHANNEL, {
      environmentId,
      ...(profileId !== undefined ? { profileId } : {}),
      ...(options?.incognito !== undefined ? { incognito: options.incognito } : {}),
      ...(options?.tabNonce !== undefined ? { tabNonce: options.tabNonce } : {}),
    }),
  clearCookies: (input?: DesktopPreviewClearDataInput) =>
    ipcRenderer.invoke(C.PREVIEW_CLEAR_COOKIES_CHANNEL, input),
  clearCache: (input?: DesktopPreviewClearDataInput) =>
    ipcRenderer.invoke(C.PREVIEW_CLEAR_CACHE_CHANNEL, input),
  certTrust: Object.freeze({
    list: () => ipcRenderer.invoke(C.PREVIEW_CERT_TRUST_LIST_CHANNEL),
    revoke: (input: { readonly partition: string; readonly origin: string; readonly fingerprint: string }) =>
      ipcRenderer.invoke(C.PREVIEW_CERT_TRUST_REVOKE_CHANNEL, input),
    revokeAll: () => ipcRenderer.invoke(C.PREVIEW_CERT_TRUST_REVOKE_ALL_CHANNEL),
  }),
  onStateChange: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, tabId: unknown, state: unknown) => {
      if (typeof tabId !== "string" || typeof state !== "object" || state === null) return;
      listener(tabId, state as DesktopPreviewTabState);
    };
    ipcRenderer.on(C.PREVIEW_STATE_CHANGE_CHANNEL, wrappedListener);
    return () => ipcRenderer.removeListener(C.PREVIEW_STATE_CHANGE_CHANNEL, wrappedListener);
  },
  onOpenLink: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, linkEvent: unknown) => {
      if (typeof linkEvent !== "object" || linkEvent === null) return;
      listener(linkEvent as DesktopPreviewOpenLinkEvent);
    };
    ipcRenderer.on(C.PREVIEW_OPEN_LINK_CHANNEL, wrappedListener);
    return () => ipcRenderer.removeListener(C.PREVIEW_OPEN_LINK_CHANNEL, wrappedListener);
  },
  onAgentTab: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, request: unknown) => {
      if (typeof request !== "object" || request === null) return;
      const { action, threadKey, tabId, url, profileId, expiresInMs, deadlineAtMs } = request as Record<string, unknown>;
      if (typeof threadKey !== "string" || typeof tabId !== "string") return;
      // P3-S: a relayed request is acted on only before its deadline. The wall clock must be before deadlineAtMs and
      // agree with expiresInMs (a backward step would leave more time than main gave): otherwise nothing happens.
      if (expiresInMs !== undefined || deadlineAtMs !== undefined) {
        if (typeof expiresInMs !== "number" || typeof deadlineAtMs !== "number") return;
        const left = deadlineAtMs - Date.now();
        if (!(left > 0) || left > expiresInMs + 50) return;
      }
      if (action === "open" && typeof url === "string") {
        // Browser 4.1: the profile of screen.openTab({ incognito | profileId }) ("incognito" or a named id, as
        // ScreenTabLeapfrog checks it). A malformed one drops the request: opening it in the default profile instead
        // would put an incognito page in the persistent session.
        if (profileId !== undefined && (typeof profileId !== "string" || !/^[A-Za-z0-9_-]{1,64}$/.test(profileId))) return;
        listener({ action, threadKey, tabId, url, ...(profileId !== undefined ? { profileId } : {}) });
      } else if (action === "close" || action === "wake") listener({ action, threadKey, tabId });
    };
    ipcRenderer.on(C.PREVIEW_AGENT_TAB_CHANNEL, wrappedListener);
    agentTabListenerCount += 1;
    if (agentTabListenerCount === 1) {
      ipcRenderer.send(C.PREVIEW_AGENT_TAB_READY_CHANNEL, { active: true });
    }
    let unsubscribed = false;
    return () => {
      if (unsubscribed) return;
      unsubscribed = true;
      ipcRenderer.removeListener(C.PREVIEW_AGENT_TAB_CHANNEL, wrappedListener);
      agentTabListenerCount = Math.max(0, agentTabListenerCount - 1);
      if (agentTabListenerCount === 0) {
        ipcRenderer.send(C.PREVIEW_AGENT_TAB_READY_CHANNEL, { active: false });
      }
    };
  },
  captureScreenshot: (tabId) => ipcRenderer.invoke(C.PREVIEW_CAPTURE_SCREENSHOT_CHANNEL, { tabId }),
  revealArtifact: (path) => ipcRenderer.invoke(C.PREVIEW_REVEAL_ARTIFACT_CHANNEL, { path }),
  copyArtifactToClipboard: (path) => ipcRenderer.invoke(C.PREVIEW_COPY_ARTIFACT_CHANNEL, { path }),
  recording: Object.freeze({
    startScreencast: (tabId: string) => ipcRenderer.invoke(C.PREVIEW_RECORDING_START_CHANNEL, { tabId }),
    stopScreencast: (tabId: string) => ipcRenderer.invoke(C.PREVIEW_RECORDING_STOP_CHANNEL, { tabId }),
    save: (tabId: string, mimeType: string, data: Uint8Array) =>
      ipcRenderer.invoke(C.PREVIEW_RECORDING_SAVE_CHANNEL, { tabId, mimeType, data }),
    onInput: (listener: (event: DesktopPreviewRecordingInputEvent) => void) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, event: unknown) => {
        if (typeof event !== "object" || event === null) return;
        listener(event as DesktopPreviewRecordingInputEvent);
      };
      ipcRenderer.on(C.PREVIEW_RECORDING_INPUT_CHANNEL, wrappedListener);
      return () => ipcRenderer.removeListener(C.PREVIEW_RECORDING_INPUT_CHANNEL, wrappedListener);
    },
    onPrivate: (listener: (event: DesktopPreviewRecordingPrivateEvent) => void) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, event: unknown) => {
        if (typeof event !== "object" || event === null) return;
        listener(event as DesktopPreviewRecordingPrivateEvent);
      };
      ipcRenderer.on(C.PREVIEW_RECORDING_PRIVATE_CHANNEL, wrappedListener);
      return () => ipcRenderer.removeListener(C.PREVIEW_RECORDING_PRIVATE_CHANNEL, wrappedListener);
    },
  }),
  createLocalFilePreviewUrl: (input) =>
    ipcRenderer.invoke(C.PREVIEW_CREATE_LOCAL_FILE_URL_CHANNEL, {
      filePath: input.filePath,
      ...(input.workspaceRoot !== undefined ? { workspaceRoot: input.workspaceRoot } : {}),
    }),
  permissions: Object.freeze({
    respond: (requestId: string, decision: DesktopPreviewPermissionResponseDecision) =>
      ipcRenderer.invoke(C.PREVIEW_PERMISSION_RESPOND_CHANNEL, { requestId, decision }),
    listPending: () => ipcRenderer.invoke(C.PREVIEW_PERMISSION_LIST_CHANNEL),
    onRequest: (listener: (request: DesktopPreviewPermissionRequest) => void) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, request: unknown) => {
        if (typeof request !== "object" || request === null) return;
        listener(request as DesktopPreviewPermissionRequest);
      };
      ipcRenderer.on(C.PREVIEW_PERMISSION_REQUEST_CHANNEL, wrappedListener);
      permissionRequestListenerCount += 1;
      if (permissionRequestListenerCount === 1) {
        ipcRenderer.send(C.PREVIEW_PERMISSION_DOCK_READY_CHANNEL, { active: true });
      }
      let unsubscribed = false;
      return () => {
        if (unsubscribed) return;
        unsubscribed = true;
        ipcRenderer.removeListener(C.PREVIEW_PERMISSION_REQUEST_CHANNEL, wrappedListener);
        permissionRequestListenerCount = Math.max(0, permissionRequestListenerCount - 1);
        if (permissionRequestListenerCount === 0) {
          ipcRenderer.send(C.PREVIEW_PERMISSION_DOCK_READY_CHANNEL, { active: false });
        }
      };
    },
    onSettled: (listener: (event: DesktopPreviewPermissionSettledEvent) => void) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, event: unknown) => {
        if (typeof event !== "object" || event === null) return;
        listener(event as DesktopPreviewPermissionSettledEvent);
      };
      ipcRenderer.on(C.PREVIEW_PERMISSION_SETTLED_CHANNEL, wrappedListener);
      return () => ipcRenderer.removeListener(C.PREVIEW_PERMISSION_SETTLED_CHANNEL, wrappedListener);
    },
  }),
  annotation: Object.freeze({
    startPick: (tabId: string, options?: DesktopPreviewAnnotationStartOptions) =>
      ipcRenderer.invoke(C.PREVIEW_START_PICK_CHANNEL, {
        tabId,
        ...(options?.theme !== undefined ? { theme: options.theme } : {}),
        ...(options?.sendEnabled !== undefined ? { sendEnabled: options.sendEnabled } : {}),
      }),
    cancelPick: (tabId: string) =>
      ipcRenderer.invoke(C.PREVIEW_CANCEL_PICK_CHANNEL, { tabId }),
    setTheme: (tabId: string, theme: DesktopPreviewAnnotationThemeMode) =>
      ipcRenderer.invoke(C.PREVIEW_SET_ANNOTATION_THEME_CHANNEL, { tabId, theme }),
    setSendEnabled: (tabId: string, enabled: boolean) =>
      ipcRenderer.invoke(C.PREVIEW_SET_ANNOTATION_SEND_ENABLED_CHANNEL, { tabId, enabled }),
    onCaptured: (listener: (event: DesktopPreviewAnnotationCapturedEvent) => void) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, event: unknown) => {
        if (typeof event !== "object" || event === null) return;
        const payload = event as Record<string, unknown>;
        if (
          typeof payload["tabId"] !== "string" ||
          typeof payload["annotation"] !== "object" ||
          payload["annotation"] === null
        ) {
          return;
        }
        listener(event as DesktopPreviewAnnotationCapturedEvent);
      };
      ipcRenderer.on(C.PREVIEW_ANNOTATION_CAPTURED_CHANNEL, wrappedListener);
      return () => ipcRenderer.removeListener(C.PREVIEW_ANNOTATION_CAPTURED_CHANNEL, wrappedListener);
    },
    onPickStateChange: (listener: (event: DesktopPreviewPickStateEvent) => void) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, event: unknown) => {
        if (typeof event !== "object" || event === null) return;
        const payload = event as Record<string, unknown>;
        if (typeof payload["tabId"] !== "string" || typeof payload["active"] !== "boolean") {
          return;
        }
        listener({ tabId: payload["tabId"], active: payload["active"] });
      };
      ipcRenderer.on(C.PREVIEW_PICK_STATE_CHANNEL, wrappedListener);
      return () => ipcRenderer.removeListener(C.PREVIEW_PICK_STATE_CHANNEL, wrappedListener);
    },
  }),
  downloads: Object.freeze({
    list: () => ipcRenderer.invoke(C.PREVIEW_DOWNLOADS_LIST_CHANNEL),
    cancel: (downloadId: string) => ipcRenderer.invoke(C.PREVIEW_DOWNLOAD_CANCEL_CHANNEL, { downloadId }),
    onUpdate: (listener: (record: DesktopPreviewDownloadRecord) => void) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, record: unknown) => {
        if (typeof record !== "object" || record === null) return;
        listener(record as DesktopPreviewDownloadRecord);
      };
      ipcRenderer.on(C.PREVIEW_DOWNLOAD_UPDATE_CHANNEL, wrappedListener);
      return () => ipcRenderer.removeListener(C.PREVIEW_DOWNLOAD_UPDATE_CHANNEL, wrappedListener);
    },
  }),
  prompts: Object.freeze({
    respond: (requestId: string, response: DesktopPreviewPromptResponse) =>
      ipcRenderer.invoke(C.PREVIEW_PROMPT_RESPOND_CHANNEL, {
        requestId,
        accepted: response.accepted,
        ...(response.value !== undefined ? { value: response.value } : {}),
      }),
    listPending: () => ipcRenderer.invoke(C.PREVIEW_PROMPT_LIST_CHANNEL),
    onRequest: (listener: (request: DesktopPreviewPromptRequest) => void) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, request: unknown) => {
        if (typeof request !== "object" || request === null) return;
        listener(request as DesktopPreviewPromptRequest);
      };
      ipcRenderer.on(C.PREVIEW_PROMPT_REQUEST_CHANNEL, wrappedListener);
      promptRequestListenerCount += 1;
      if (promptRequestListenerCount === 1) {
        ipcRenderer.send(C.PREVIEW_PROMPT_READY_CHANNEL, { active: true });
      }
      let unsubscribed = false;
      return () => {
        if (unsubscribed) return;
        unsubscribed = true;
        ipcRenderer.removeListener(C.PREVIEW_PROMPT_REQUEST_CHANNEL, wrappedListener);
        promptRequestListenerCount = Math.max(0, promptRequestListenerCount - 1);
        if (promptRequestListenerCount === 0) {
          ipcRenderer.send(C.PREVIEW_PROMPT_READY_CHANNEL, { active: false });
        }
      };
    },
    onSettled: (listener: (event: DesktopPreviewPromptSettledEvent) => void) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, event: unknown) => {
        if (typeof event !== "object" || event === null) return;
        listener(event as DesktopPreviewPromptSettledEvent);
      };
      ipcRenderer.on(C.PREVIEW_PROMPT_SETTLED_CHANNEL, wrappedListener);
      return () => ipcRenderer.removeListener(C.PREVIEW_PROMPT_SETTLED_CHANNEL, wrappedListener);
    },
  }),
} satisfies DesktopPreviewBridge);

type PermissionGuideTargetInput = {
  readonly bundlePath?: string;
  readonly name?: string;
  /** The running app itself (main resolves its own bundle); never combined with bundlePath. */
  readonly self?: true;
};

function normalizePermissionGuideTarget(
  target: unknown,
): { readonly ok: true; readonly target?: PermissionGuideTargetInput } | { readonly ok: false } {
  if (target === undefined) return { ok: true };
  if (typeof target !== "object" || target === null || Array.isArray(target)) return { ok: false };
  const record = target as Record<string, unknown>;
  for (const key of Object.keys(record)) {
    if (key !== "bundlePath" && key !== "name" && key !== "self") return { ok: false };
  }
  const bundlePath = Object.hasOwn(record, "bundlePath") ? record["bundlePath"] : undefined;
  const name = Object.hasOwn(record, "name") ? record["name"] : undefined;
  const self = Object.hasOwn(record, "self") ? record["self"] : undefined;
  if (bundlePath !== undefined && typeof bundlePath !== "string") return { ok: false };
  if (name !== undefined && typeof name !== "string") return { ok: false };
  if (self !== undefined && (self !== true || bundlePath !== undefined)) return { ok: false };
  const normalized: { bundlePath?: string; name?: string; self?: true } = {};
  if (bundlePath !== undefined) normalized.bundlePath = bundlePath;
  if (name !== undefined) normalized.name = name;
  if (self === true) normalized.self = true;
  return { ok: true, target: normalized };
}

// Update state payload validation lives in ./updates/updateStateValidator.ts (zero Node builtins).
// SnapShot event payload validation lives in ./snapShot/snapShotStateValidator.ts (zero Node builtins).

const UPDATE_STATUSES = new Set([
  "disabled", "idle", "checking", "up-to-date", "up_to_date", "available", "downloading", "staging", "ready", "downloaded",
  "restarting_confirm_active", "restarting_stopping_work", "restarting_swapping", "relaunching",
  "error", "error_retryable", "error_permission", "error_disk_space", "error_translocated_or_readonly",
  "timeout_stalled", "unlinked_bundle_restart_required",
]);
const UPDATE_CHANNELS = new Set(["latest", "nightly", "dev"]);
const UPDATE_POLICIES = new Set(["restart-when-idle", "install-on-quit", "paused"]);
const UPDATE_STAGING_PHASES = new Set(["mounting", "extracting", "verifying_signature", "preplacing", "cleaning"]);
const UPDATE_STOPPING_STEPS = new Set(["pausing_runs", "flushing_threads", "closing_helpers", "swapping"]);
const UPDATE_ERROR_DETAIL_CTX = new Set(["check", "download", "stage", "restart", "environment"]);

function isReleaseNotesArray(value: unknown): boolean {
  if (!Array.isArray(value)) return false;
  return value.every((entry) => {
    if (typeof entry !== "object" || entry === null || Array.isArray(entry)) return false;
    const n = entry as Record<string, unknown>;
    return (
      typeof n["version"] === "string" &&
      Array.isArray(n["items"]) &&
      n["items"].every((line) => typeof line === "string") &&
      typeof n["totalItems"] === "number" &&
      Number.isFinite(n["totalItems"]) &&
      n["totalItems"] >= 0 &&
      (n["intro"] === undefined || typeof n["intro"] === "string") &&
      (n["stats"] === undefined || typeof n["stats"] === "string") &&
      (n["releasedAt"] === undefined || typeof n["releasedAt"] === "string")
    );
  });
}

const SNAPSHOT_MODES = new Set(["interactive", "window", "display", "rect"]);
const SNAPSHOT_ACCESS = new Set(["granted", "denied", "restricted", "not-determined", "unknown"]);
const SNAPSHOT_ERRS = new Set([
  "UNSUPPORTED_PLATFORM", "SCREEN_RECORDING_PERMISSION_DENIED", "CAPTURE_CANCELLED", "CAPTURE_TIMEOUT",
  "CAPTURE_FAILED", "CAPTURE_EMPTY", "CAPTURE_INVALID_PNG", "INVALID_OPTIONS", "MODE_NOT_ALLOWED", "CAPTURE_BUSY",
]);
const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const isSnapShotSource = (v: unknown): boolean => v === "shortcut" || v === "composer";
function isSnapShotContextPayload(v: unknown): boolean {
  if (!isObj(v) || typeof v["capturedAt"] !== "string") return false;
  return (v["appName"] === undefined || typeof v["appName"] === "string")
    && (v["windowTitle"] === undefined || typeof v["windowTitle"] === "string")
    && (v["bundleId"] === undefined || typeof v["bundleId"] === "string")
    && (v["accessibilitySummary"] === undefined || typeof v["accessibilitySummary"] === "string");
}
function isSnapShotStatePayload(v: unknown): v is DesktopSnapShotState {
  if (!isObj(v) || !isObj(v["settings"])) return false;
  const cfg = v["settings"];
  return typeof v["supported"] === "boolean" && typeof v["platform"] === "string"
    && (v["unsupportedReason"] === null || typeof v["unsupportedReason"] === "string")
    && typeof v["screenRecordingStatus"] === "string" && SNAPSHOT_ACCESS.has(v["screenRecordingStatus"])
    && typeof v["accessibilityGranted"] === "boolean" && typeof v["shortcutRegistered"] === "boolean"
    && (v["shortcutError"] === null || typeof v["shortcutError"] === "string") && typeof v["capturing"] === "boolean"
    && typeof cfg["enabled"] === "boolean" && typeof cfg["shortcut"] === "string"
    && typeof cfg["includeAccessibility"] === "boolean"
    && (cfg["defaultMode"] === "interactive" || cfg["defaultMode"] === "window") && typeof cfg["playSound"] === "boolean";
}
function isDesktopSnapShotEventPayload(v: unknown): v is DesktopSnapShotEvent {
  if (!isObj(v)) return false;
  if (v["type"] === "capturing") return isSnapShotSource(v["source"]) && typeof v["mode"] === "string" && SNAPSHOT_MODES.has(v["mode"]);
  if (v["type"] === "cancelled") return isSnapShotSource(v["source"]);
  if (v["type"] === "state") return isSnapShotStatePayload(v["state"]);
  if (v["type"] === "error") {
    return isSnapShotSource(v["source"]) && typeof v["code"] === "string" && SNAPSHOT_ERRS.has(v["code"])
      && typeof v["message"] === "string" && (v["accessStatus"] === undefined || (typeof v["accessStatus"] === "string" && SNAPSHOT_ACCESS.has(v["accessStatus"])));
  }
  if (v["type"] === "captured" && isSnapShotSource(v["source"]) && isObj(v["result"])) {
    const r = v["result"];
    return r["ok"] === true && r["mimeType"] === "image/png" && typeof r["mode"] === "string" && SNAPSHOT_MODES.has(r["mode"])
      && typeof r["byteLength"] === "number" && Number.isFinite(r["byteLength"]) && r["byteLength"] >= 0
      && typeof r["base64"] === "string" && (r["context"] === undefined || isSnapShotContextPayload(r["context"]));
  }
  return false;
}

function isNonNegOpt(v: unknown): boolean {
  return v === undefined || (typeof v === "number" && Number.isFinite(v) && v >= 0);
}

function isDesktopUpdateStatePayload(value: unknown): value is DesktopUpdateState {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const s = value as Record<string, unknown>;
  if (
    typeof s["installPolicy"] !== "string" || !UPDATE_POLICIES.has(s["installPolicy"]) ||
    typeof s["status"] !== "string" || !UPDATE_STATUSES.has(s["status"]) ||
    typeof s["channel"] !== "string" || !UPDATE_CHANNELS.has(s["channel"]) ||
    (s["epoch"] !== undefined && typeof s["epoch"] !== "string") ||
    (s["seq"] !== undefined && (typeof s["seq"] !== "number" || !Number.isSafeInteger(s["seq"]) || s["seq"] < 0)) ||
    typeof s["enabled"] !== "boolean" || typeof s["currentVersion"] !== "string" ||
    typeof s["hostArch"] !== "string" || typeof s["appArch"] !== "string" ||
    typeof s["runningUnderArm64Translation"] !== "boolean" || typeof s["canRetry"] !== "boolean" ||
    !isReleaseNotesArray(s["releaseNotes"]) ||
    typeof s["omittedReleaseCount"] !== "number" || !Number.isFinite(s["omittedReleaseCount"]) || s["omittedReleaseCount"] < 0 ||
    (s["downloadPercent"] !== null && (typeof s["downloadPercent"] !== "number" || !Number.isFinite(s["downloadPercent"]) || s["downloadPercent"] < 0 || s["downloadPercent"] > 100)) ||
    (s["availableVersion"] !== null && typeof s["availableVersion"] !== "string") ||
    (s["downloadedVersion"] !== null && typeof s["downloadedVersion"] !== "string") ||
    (s["stagedVersion"] !== undefined && s["stagedVersion"] !== null && typeof s["stagedVersion"] !== "string") ||
    (s["stagingPhase"] !== undefined && s["stagingPhase"] !== null && (typeof s["stagingPhase"] !== "string" || !UPDATE_STAGING_PHASES.has(s["stagingPhase"]))) ||
    (s["preStaged"] !== undefined && typeof s["preStaged"] !== "boolean") ||
    (s["checkedAt"] !== null && typeof s["checkedAt"] !== "string") ||
    (s["message"] !== null && typeof s["message"] !== "string") ||
    (s["errorContext"] !== null && s["errorContext"] !== "check" && s["errorContext"] !== "download" && s["errorContext"] !== "install") ||
    (s["recoveryStatus"] !== null && s["recoveryStatus"] !== "restoring" && s["recoveryStatus"] !== "needs-network") ||
    (s["pendingRestartWorkCount"] != null && !isNonNegOpt(s["pendingRestartWorkCount"])) ||
    (s["pendingRestartReason"] !== null && s["pendingRestartReason"] !== "running-work" && s["pendingRestartReason"] !== "busy" && s["pendingRestartReason"] !== "unknown" && s["pendingRestartReason"] !== "paused") ||
    (s["notAppliedVersion"] !== undefined && typeof s["notAppliedVersion"] !== "string") ||
    (s["installationNotice"] !== undefined && typeof s["installationNotice"] !== "string")
  ) return false;
  const pr = s["progress"];
  if (pr !== undefined && pr !== null) {
    if (typeof pr !== "object" || Array.isArray(pr)) return false;
    const p = pr as Record<string, unknown>;
    if ((p["percent"] !== null && (typeof p["percent"] !== "number" || !Number.isFinite(p["percent"]) || p["percent"] < 0 || p["percent"] > 100)) || !isNonNegOpt(p["transferredBytes"]) || !isNonNegOpt(p["totalBytes"]) || !isNonNegOpt(p["bytesPerSecond"])) return false;
  }
  const rs = s["restart"];
  if (rs !== undefined && rs !== null) {
    if (typeof rs !== "object" || Array.isArray(rs)) return false;
    const r = rs as Record<string, unknown>;
    if (typeof r["attemptId"] !== "string" || typeof r["startedAtMs"] !== "number" || !Number.isFinite(r["startedAtMs"]) || typeof r["deadlineMs"] !== "number" || !Number.isFinite(r["deadlineMs"]) || typeof r["preStaged"] !== "boolean" || (r["activeWorkCount"] !== null && (typeof r["activeWorkCount"] !== "number" || !Number.isSafeInteger(r["activeWorkCount"]) || r["activeWorkCount"] < 0)) || (r["activeWorkLabel"] !== undefined && typeof r["activeWorkLabel"] !== "string") || (r["stoppingStep"] !== undefined && (typeof r["stoppingStep"] !== "string" || !UPDATE_STOPPING_STEPS.has(r["stoppingStep"]))) || (r["stalled"] !== undefined && typeof r["stalled"] !== "boolean") || (r["uiOnlyAvailable"] !== undefined && typeof r["uiOnlyAvailable"] !== "boolean")) return false;
  }
  const hc = s["hostCore"];
  if (hc != null && (!isObj(hc) || typeof hc["runningVersion"] !== "string" || typeof hc["shippedVersion"] !== "string" || typeof hc["replaceQueued"] !== "boolean" || (hc["busyThreads"] !== null && !isNonNegOpt(hc["busyThreads"])))) return false;
  const ed = s["errorDetail"];
  if (ed !== undefined && ed !== null) {
    if (typeof ed !== "object" || Array.isArray(ed)) return false;
    const e = ed as Record<string, unknown>;
    if (typeof e["context"] !== "string" || !UPDATE_ERROR_DETAIL_CTX.has(e["context"]) || (e["code"] !== null && typeof e["code"] !== "string") || typeof e["message"] !== "string" || !isNonNegOpt(e["requiredBytes"]) || !isNonNegOpt(e["availableBytes"]) || (e["logPath"] !== undefined && typeof e["logPath"] !== "string") || (e["manualDownloadVersion"] !== undefined && typeof e["manualDownloadVersion"] !== "string")) return false;
  }
  const la = s["lastAppliedUpdate"];
  if (la !== undefined) {
    if (typeof la !== "object" || la === null || Array.isArray(la)) return false;
    const a = la as Record<string, unknown>;
    if (typeof a["fromVersion"] !== "string" || typeof a["targetVersion"] !== "string" || !isReleaseNotesArray(a["releaseNotes"])) return false;
  }
  const lf = s["lastInstallFailure"];
  if (lf !== undefined) {
    if (typeof lf !== "object" || lf === null || Array.isArray(lf)) return false;
    const f = lf as Record<string, unknown>;
    if (typeof f["version"] !== "string" || (f["installerExitCode"] !== null && (typeof f["installerExitCode"] !== "number" || !Number.isSafeInteger(f["installerExitCode"]))) || (f["folder"] !== null && typeof f["folder"] !== "string") || (f["helperExitCode"] !== undefined && (typeof f["helperExitCode"] !== "number" || !Number.isSafeInteger(f["helperExitCode"]))) || (f["reason"] !== undefined && typeof f["reason"] !== "string") || (f["blocker"] !== undefined && typeof f["blocker"] !== "string") || (f["detail"] !== undefined && typeof f["detail"] !== "string")) return false;
  }
  const pd = s["pendingUpdate"];
  if (pd !== null) {
    if (typeof pd !== "object" || Array.isArray(pd)) return false;
    const p = pd as Record<string, unknown>;
    if (typeof p["version"] !== "string" || typeof p["channel"] !== "string" || !UPDATE_CHANNELS.has(p["channel"]) || typeof p["downloadedAt"] !== "string") return false;
  }
  return true;
}

function isDesktopPasskeyStatePayload(value: unknown): value is DesktopPasskeyStateSnapshot {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const root = value as Record<string, unknown>;
  const status = root["status"];
  if (typeof status !== "object" || status === null || Array.isArray(status)) return false;
  const s = status as Record<string, unknown>;
  if (
    typeof s["available"] !== "boolean" ||
    (s["platform"] !== "mac_os" &&
      s["platform"] !== "windows" &&
      s["platform"] !== "linux" &&
      s["platform"] !== "unsupported") ||
    typeof s["supportsAssertion"] !== "boolean" ||
    typeof s["supportsRegistration"] !== "boolean" ||
    typeof s["requiresUserPresence"] !== "boolean" ||
    (s["unavailableReason"] !== null && typeof s["unavailableReason"] !== "string")
  ) {
    return false;
  }
  const activePrompt = root["activePrompt"];
  if (activePrompt === null) return true;
  if (typeof activePrompt !== "object" || Array.isArray(activePrompt)) return false;
  const p = activePrompt as Record<string, unknown>;
  return (
    typeof p["requestId"] === "string" &&
    (p["operation"] === "assert" || p["operation"] === "register") &&
    typeof p["rpId"] === "string" &&
    typeof p["origin"] === "string" &&
    (p["phase"] === "pending_presence" ||
      p["phase"] === "blocked_origin" ||
      p["phase"] === "cancelled" ||
      p["phase"] === "timed_out" ||
      p["phase"] === "unavailable" ||
      p["phase"] === "completed") &&
    typeof p["requiresUserPresence"] === "boolean" &&
    typeof p["startedAt"] === "string" &&
    (p["settledAt"] === null || typeof p["settledAt"] === "string") &&
    (p["detail"] === null || typeof p["detail"] === "string")
  );
}

// Perf-R1 idle memory reclaim (window/idleMemoryReclaimWindow.ts), trusted top frame only (never guestPreload.cts):
// main asks for this page's memory numbers, after clearing Blink's WebCache when told to; the page reports view changes.
// Before a GC main asks the page to drop its caches ("flush-caches"), answered once the page's listeners are done.
// "private-bytes" answers this process's private memory for the low-memory log (runtime/lowMemoryWatchdog.ts).
const memoryFlushListeners = new Set<() => void | Promise<void>>();
if (hostTrusted) {
  ipcRenderer.on("goat2:renderer-memory-probe", (_event: unknown, request: unknown) => {
    const { id, op } = (typeof request === "object" && request !== null ? request : {}) as { id?: unknown; op?: unknown };
    if (typeof id !== "number") return;
    const answer = (values: object): void => ipcRenderer.send("goat2:renderer-memory-sample", { id, ...values });
    if (op === "flush-caches") return void Promise.allSettled([...memoryFlushListeners].map(async (listener) => listener())).then(() => answer({}));
    if (op === "private-bytes") return void process.getProcessMemoryInfo().then((memory) => answer({ privateBytes: memory.private * 1024 }), () => answer({}));
    try {
      if (op === "clear-web-cache") webFrame.clearCache();
      const heap = process.getHeapStatistics();
      let webCacheReclaimableBytes = 0;
      for (const kind of Object.values(webFrame.getResourceUsage())) webCacheReclaimableBytes += Math.max(0, kind.size - kind.liveSize);
      answer({ heapUsedBytes: heap.usedHeapSize * 1024, heapTotalBytes: heap.totalHeapSize * 1024,
        blinkAllocatedBytes: process.getBlinkMemoryInfo().allocated * 1024, webCacheReclaimableBytes });
    } catch {
      answer({});
    }
  });
}
if (hostTrusted && (info as { bench?: unknown }).bench === true) (require("./bench/benchProbe.ts") as typeof import("./bench/benchProbe.ts")).installPreloadBenchProbe(ipcRenderer, () => hostEndpoint.status, hostEndpointListeners); // Part 14 bench mode only
// macOS window chrome for the page's top-left controls (apps/web/src/lib/windowControlsOverlay.ts): where the traffic
// lights end for this macOS generation (read on first ask), and whether native full screen hides them (main sends each
// change and the state at every app load, window/appWindowLifecycle.ts). Trusted pages only, like getWindowZoomFactor.
let macosTitlebar: import("./window/macosWindowButtons.ts").MacosTitlebarMetrics | null | undefined;
const readMacosTitlebar = (): import("./window/macosWindowButtons.ts").MacosTitlebarMetrics | null => {
  if (macosTitlebar !== undefined) return macosTitlebar;
  macosTitlebar = process.platform === "darwin"
    ? (require("./window/macosWindowButtons.ts") as typeof import("./window/macosWindowButtons.ts")).readMacosTitlebarMetrics(
        typeof process.getSystemVersion === "function" ? process.getSystemVersion() : null,
      )
    : null;
  return macosTitlebar;
};
let windowFullscreen = hostTrusted && info.windowFullscreen === true;
const windowFullscreenListeners = new Set<(fullscreen: boolean) => void>();
if (hostTrusted) {
  ipcRenderer.on("goat2:window-fullscreen", (_event: unknown, fullscreen: unknown) => {
    if (typeof fullscreen !== "boolean" || fullscreen === windowFullscreen) return;
    windowFullscreen = fullscreen;
    for (const listener of [...windowFullscreenListeners]) {
      try {
        listener(fullscreen);
      } catch {
        // One page listener's error never stops the others.
      }
    }
  });
}
const trustedDesktopApi = Object.freeze({
  noteRendererActivity: (kind: string): void => ipcRenderer.send("goat2:renderer-activity", kind),
  onMemoryFlushRequest: (listener: () => void | Promise<void>): (() => void) => {
    if (typeof listener !== "function") return () => undefined;
    memoryFlushListeners.add(listener);
    return () => void memoryFlushListeners.delete(listener);
  },
  openPermissionGuide: (pane: string, target?: PermissionGuideTargetInput): Promise<boolean> => {
    if (pane !== "accessibility" && pane !== "screen-recording") return Promise.resolve(false);
    const normalized = normalizePermissionGuideTarget(target);
    if (!normalized.ok) return Promise.resolve(false);
    return normalized.target === undefined
      ? ipcRenderer.invoke("goat2:open-permission-guide", pane)
      : ipcRenderer.invoke("goat2:open-permission-guide", pane, normalized.target);
  },
  closePermissionGuide: (): Promise<boolean> => ipcRenderer.invoke("goat2:close-permission-guide"),
  requestComputerUsePermission: (): Promise<unknown> => ipcRenderer.invoke("goat2:request-computer-use-permission"),
  getCuaMiniHudEnabled: (): Promise<boolean> => ipcRenderer.invoke("goat2:cua-mini-hud-get-enabled"),
  setCuaMiniHudEnabled: (enabled: boolean): Promise<boolean> =>
    ipcRenderer.invoke("goat2:cua-mini-hud-set-enabled", enabled === true),
  getLoginItemState: (): Promise<DesktopLoginItemState> => ipcRenderer.invoke("goat2:login-item-get-state"),
  getChromiumSandboxStatus: (): Promise<unknown> => ipcRenderer.invoke("goat2:chromium-sandbox-get-status"),
  setLoginItemEnabled: (enabled: boolean): Promise<DesktopLoginItemState> =>
    typeof enabled === "boolean"
      ? ipcRenderer.invoke("goat2:login-item-set-enabled", enabled)
      : Promise.resolve({ supported: false, enabled: false, systemState: null, unsupportedReason: null, ok: false, errorCode: "invalid_input" }),
  openSystemSettings: (pane: string, target?: PermissionGuideTargetInput): Promise<boolean> => {
    if (!["screen-recording", "accessibility", "input-monitoring", "full-disk-access", "microphone", "notifications", "automation"].includes(pane)) return Promise.resolve(false);
    const normalized = normalizePermissionGuideTarget(target);
    if (!normalized.ok) return Promise.resolve(false);
    return normalized.target === undefined
      ? ipcRenderer.invoke("goat2:open-system-settings", pane)
      : ipcRenderer.invoke("goat2:open-system-settings", pane, normalized.target);
  },
  setUiStrings: (payload: { locale: string; strings: Record<string, string> }): void => ipcRenderer.send("goat2:ui-strings", payload),
  setTrayMenu: (payload: import('./tray/trayMenuPayload.ts').TrayMenuPayload): void => ipcRenderer.send("goat2:tray-menu", payload),
  onTrayAction: (listener: (action: import('./tray/trayMenuPayload.ts').TrayAction) => void): (() => void) => {
    const wrapped = (_event: Electron.IpcRendererEvent, payload: unknown) => {
      if (typeof payload !== 'object' || payload === null) return;
      const action = payload as Record<string, unknown>;
      if (action.kind === 'inbox' || action.kind === 'new-thread' || action.kind === 'stop-all-computer-use') {
        listener({ kind: action.kind });
      } else if (action.kind === 'open-thread' && typeof action.threadId === 'string' && action.threadId.length > 0 && action.threadId.length <= 200) {
        listener({ kind: 'open-thread', threadId: action.threadId });
      } else if (
        action.kind === 'open-bot' &&
        typeof action.botId === 'string' && action.botId.length > 0 && action.botId.length <= 200 &&
        typeof action.threadId === 'string' && action.threadId.length > 0 && action.threadId.length <= 200
      ) {
        listener({ kind: 'open-bot', botId: action.botId, threadId: action.threadId });
      }
    };
    ipcRenderer.on("goat2:tray-action", wrapped);
    return () => ipcRenderer.removeListener("goat2:tray-action", wrapped);
  },
  preview,
  onMenuAction: (listener: (action: string) => void): (() => void) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, action: unknown) => {
      if (typeof action !== "string") return;
      listener(action);
    };
    ipcRenderer.on(MENU_ACTION_CHANNEL, wrappedListener);
    return () => ipcRenderer.removeListener(MENU_ACTION_CHANNEL, wrappedListener);
  },
  getWindowZoomFactor: (): number => webFrame.getZoomFactor(),
  getWindowFullscreenState: (): boolean => windowFullscreen,
  onWindowFullscreenStateChange: (listener: (fullscreen: boolean) => void): (() => void) => {
    if (typeof listener !== "function") return () => undefined;
    windowFullscreenListeners.add(listener);
    return () => {
      windowFullscreenListeners.delete(listener);
    };
  },
  getMacosTitlebarMetrics: readMacosTitlebar,
  onTrackpadScrollEnd: (listener: () => void): (() => void) => {
    const handler = () => listener();
    ipcRenderer.on("goat2:trackpad-scroll-end", handler);
    return () => ipcRenderer.removeListener("goat2:trackpad-scroll-end", handler);
  },
  onSystemWake: (listener: (event: { reason: "suspend" | "resume" | "unlock-screen"; asleepMs: number | null }) => void): (() => void) => {
    const wrapped = (_event: Electron.IpcRendererEvent, payload: unknown) => {
      if (typeof payload !== "object" || payload === null) return;
      const { reason, asleepMs } = payload as Record<string, unknown>;
      if (reason !== "suspend" && reason !== "resume" && reason !== "unlock-screen") return;
      if (asleepMs !== null && (typeof asleepMs !== "number" || !Number.isFinite(asleepMs) || asleepMs < 0)) return;
      listener({ reason, asleepMs });
    };
    ipcRenderer.on("goat2:system-wake", wrapped);
    return () => ipcRenderer.removeListener("goat2:system-wake", wrapped);
  },
  getAvailableEditors: (): Promise<AvailableEditorsSnapshot> => ipcRenderer.invoke("goat2:get-available-editors"),
  openInEditor: (input: OpenInEditorInput): Promise<void> => ipcRenderer.invoke("goat2:open-in-editor", input),
  revealInFinder: (path: string): Promise<void> => ipcRenderer.invoke("goat2:reveal-in-finder", { path }),
  pickFolder: (options?: { readonly initialPath?: string }): Promise<string | null> => ipcRenderer.invoke("goat2:pick-folder", options),
  pickFolders: (options?: { readonly initialPath?: string }): Promise<string[]> => ipcRenderer.invoke("goat2:pick-folder", { ...options, multiple: true }),
  getPathForFile: (file: File): string => webUtils.getPathForFile(file),
  startFileDrag: (path: string): Promise<boolean> => ipcRenderer.invoke("goat2:start-file-drag", { path }),
  setPowerSaveBlock: (key: string, mode: PowerSaveBlockMode | null): Promise<void> => ipcRenderer.invoke("goat2:set-power-save-block", { key, mode }),
  setSecretCapture: (active: boolean, token: string): Promise<{ applied: boolean }> => ipcRenderer.invoke("goat2:set-secret-capture", { active, token }),
  voiceStealthClipboardWrite: (request: StealthClipboardWriteRequest): Promise<StealthClipboardWriteResult> =>
    ipcRenderer.invoke("goat2:voice-stealth-clipboard-write", request),
  // P15: a thread in its own window (open, or focus the one it has), closed or docked back into the main window.
  threadPopouts: Object.freeze({
    open: (request: ThreadPopoutRequest): Promise<ThreadPopoutOpenResult> => ipcRenderer.invoke("goat2:thread-popout-open", request),
    close: (ref: ThreadPopoutRef): Promise<{ closed: boolean }> => ipcRenderer.invoke("goat2:thread-popout-close", ref),
    dock: (ref: ThreadPopoutRef & { readonly keepOpen?: true; readonly panelTab?: string }): Promise<{ closed: boolean }> => ipcRenderer.invoke("goat2:thread-popout-close", { ...ref, dock: true }),
    list: (): Promise<ThreadPopoutRef[]> => ipcRenderer.invoke("goat2:thread-popout-list"),
    onClosed: (listener: (ref: ThreadPopoutRef) => void): (() => void) => {
      const wrapped = (_event: Electron.IpcRendererEvent, ref: ThreadPopoutRef) => listener(ref); ipcRenderer.on("goat2:thread-popout-closed", wrapped);
      return () => ipcRenderer.removeListener("goat2:thread-popout-closed", wrapped); },
  }),
  onDeepLink: (listener: (event: DesktopRendererDeepLink) => void): (() => void) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, payload: unknown) => {
      if (typeof payload !== "object" || payload === null) return;
      const { kind, threadId, path, url, machineId, panelTab } = payload as Record<string, unknown>;
      if (typeof url === "string" && kind === "thread" && typeof threadId === "string" && (machineId === undefined || typeof machineId === "string")) listener({ kind, threadId, url, ...(typeof machineId === "string" ? { machineId } : {}), ...(typeof panelTab === "string" ? { panelTab } : {}) });
      else if (typeof url === "string" && kind === "settings" && typeof path === "string" && /^\/settings(?:\/[a-z0-9][a-z0-9-]{0,63}){0,3}$/.test(path)) listener({ kind, path, url }); // #5621: the shape deepLinks.ts parseSettingsDeepLink builds
    };
    ipcRenderer.on("goat2:deep-link", wrappedListener);
    ipcRenderer.send("goat2:deep-link-ready");
    return () => ipcRenderer.removeListener("goat2:deep-link", wrappedListener);
  },
  onOpenFile: (listener: (filePath: string) => void): (() => void) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, filePath: unknown) => {
      if (typeof filePath !== "string") return;
      listener(filePath);
    };
    ipcRenderer.on("goat2:open-file", wrappedListener);
    ipcRenderer.send("goat2:open-file-ready");
    return () => ipcRenderer.removeListener("goat2:open-file", wrappedListener);
  },
  getUpdateState: (): Promise<DesktopUpdateState> => ipcRenderer.invoke("goat2:update-get-state"),
  setUpdateChannel: (channel: DesktopUpdateChannel): Promise<DesktopUpdateState> => ipcRenderer.invoke("goat2:update-set-channel", channel),
  setInstallPolicy: (policy: DesktopUpdateState["installPolicy"]): Promise<DesktopUpdateState> => ipcRenderer.invoke("goat2:update-set-install-policy", policy),
  checkForUpdate: (): Promise<{ checked: boolean; state: DesktopUpdateState }> => ipcRenderer.invoke("goat2:update-check"),
  downloadUpdate: (): Promise<UpdateActionResult> => ipcRenderer.invoke("goat2:update-download"),
  installUpdate: (request?: DesktopUpdateInstallRequest): Promise<UpdateActionResult> =>
    request === undefined ? ipcRenderer.invoke("goat2:update-install") : ipcRenderer.invoke("goat2:update-install", request),
  forceQuitAndRelaunchUpdate: (): Promise<UpdateActionResult> => ipcRenderer.invoke("goat2:update-force-quit-and-relaunch"),
  openUpdateLog: (): Promise<boolean> => ipcRenderer.invoke("goat2:update-open-log"),
  restartHostCore: (force: boolean): Promise<RestartHostResult> => ipcRenderer.invoke("goat2:update-restart-host", { force }),
  dismissPostUpdateNotice: (): Promise<DesktopUpdateState> => ipcRenderer.invoke("goat2:update-dismiss-post-update"),
  // GOAT 1 #3992: the workspace window mounted after an update applied; clears the awaiting-workspace install record.
  confirmUpdateWorkspace: (): Promise<ConfirmUpdateWorkspaceResult> =>
    ipcRenderer.invoke("goat2:update-confirm-workspace"),
  captureMacSnapShot: (options: MacSnapShotOptions): Promise<MacSnapShotIpcResult> =>
    ipcRenderer.invoke("goat2:mac-snapshot-capture", options),
  setStageModeTiling: (preset: StageModeTilingPreset): Promise<StageModeTilingState> =>
    ipcRenderer.invoke("goat2:stage-mode-tile", { preset }),
  getStageModeTilingState: (): Promise<StageModeTilingState> =>
    ipcRenderer.invoke("goat2:stage-mode-get-state"),
  getSnapShotState: (): Promise<DesktopSnapShotState> =>
    ipcRenderer.invoke("goat2:snapshot-get-state"),
  updateSnapShotSettings: (patch: DesktopSnapShotSettingsPatch): Promise<DesktopSnapShotState> =>
    ipcRenderer.invoke("goat2:snapshot-update-settings", patch),
  onSnapShotEvent: (listener: (event: DesktopSnapShotEvent) => void): (() => void) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, payload: unknown) => {
      if (!isDesktopSnapShotEventPayload(payload)) return;
      listener(payload);
    };
    ipcRenderer.on("goat2:snapshot-event", wrappedListener);
    let unsubscribed = false;
    return () => {
      if (unsubscribed) return;
      unsubscribed = true;
      ipcRenderer.removeListener("goat2:snapshot-event", wrappedListener);
    };
  },
  onUpdateState: (listener: (state: DesktopUpdateState) => void): (() => void) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, payload: unknown) => {
      if (!isDesktopUpdateStatePayload(payload)) return;
      listener(payload);
    };
    ipcRenderer.on("goat2:update-state", wrappedListener);
    let unsubscribed = false;
    return () => {
      if (unsubscribed) return;
      unsubscribed = true;
      ipcRenderer.removeListener("goat2:update-state", wrappedListener);
    };
  },
  passkeys: Object.freeze({
    getStatus: (): Promise<DesktopPasskeyStateSnapshot> =>
      ipcRenderer.invoke("goat2:passkey-get-status"),
    cancel: (requestId?: string): Promise<{ readonly cancelled: boolean }> =>
      requestId === undefined
        ? ipcRenderer.invoke("goat2:passkey-cancel")
        : ipcRenderer.invoke("goat2:passkey-cancel", { requestId }),
    onState: (listener: (state: DesktopPasskeyStateSnapshot) => void): (() => void) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, payload: unknown) => {
        if (!isDesktopPasskeyStatePayload(payload)) return;
        listener(payload);
      };
      ipcRenderer.on("goat2:passkey-state", wrappedListener);
      let unsubscribed = false;
      return () => {
        if (unsubscribed) return;
        unsubscribed = true;
        ipcRenderer.removeListener("goat2:passkey-state", wrappedListener);
      };
    },
  }),
  ...(() => {
    if (info.build === null) return {};
    let client: ReturnType<typeof import("./rpc/preloadMessagePortRpc.ts").createPreloadMessagePortRpc> | null = null;
    const ensure = () => {
      if (client !== null) return client;
      const rpcMod = require("./rpc/preloadMessagePortRpc.ts") as { createPreloadMessagePortRpc?: typeof import("./rpc/preloadMessagePortRpc.ts").createPreloadMessagePortRpc } | undefined;
      return typeof rpcMod?.createPreloadMessagePortRpc === "function"
        ? (client = rpcMod.createPreloadMessagePortRpc({ ipcRenderer, channel: "goat2:rpc-port" }))
        : null;
    };
    return {
      rpc: Object.freeze({
        call: <T = unknown,>(method: string, params?: unknown): Promise<T> => ensure()?.call<T>(method, params) ?? Promise.reject(new Error("rpc_unavailable")),
        subscribe: (topic: string, listener: (payload: unknown) => void): (() => void) => ensure()?.subscribe(topic, listener) ?? (() => undefined),
        isConnected: (): boolean => client?.isConnected() ?? false,
      }),
    };
  })(),
});

contextBridge.exposeInMainWorld(
  "goat2Desktop",
  Object.freeze({
    platform: process.platform,
    revealWindow: (): Promise<void> => ipcRenderer.invoke("goat2:reveal-window"),
    setNotificationBadge: (badge: { count: number; image: string | null }): Promise<void> =>
      ipcRenderer.invoke("goat2:set-notification-badge", { count: badge.count, image: badge.image }),
    // N-2: OS notifications owned by main (they outlive a reload and close on a cross-device dismissal).
    showNotification: (request: DesktopNotificationShow): Promise<boolean> => ipcRenderer.invoke("goat2:notification-show", request),
    closeNotification: (id: string): Promise<void> => ipcRenderer.invoke("goat2:notification-close", id),
    dismissNotifications: (threadId: string, kind: "ask" | "other"): Promise<number> =>
      ipcRenderer.invoke("goat2:notification-dismiss", { threadId, kind }),
    // N-3: what the OS says about GOAT's notifications, and its notification settings.
    getNotificationStatus: (): Promise<unknown> => ipcRenderer.invoke("goat2:notification-status"),
    openNotificationSettings: (): Promise<boolean> => ipcRenderer.invoke("goat2:open-notification-settings"),
    onNotificationClick: (listener: (click: { id: string; threadId: string }) => void): (() => void) => {
      const wrapped = (_event: Electron.IpcRendererEvent, click: { id: string; threadId: string }) => listener(click);
      ipcRenderer.on("goat2:notification-click", wrapped);
      ipcRenderer.send("goat2:notification-click-ready");
      return () => ipcRenderer.removeListener("goat2:notification-click", wrapped);
    },
    openExternal: (url: string): Promise<boolean> => ipcRenderer.invoke("goat2:open-external", url),
    ...(info.build === null ? {} : { ...trustedDesktopApi, ...(require("./window/panelZoomPreload.ts") as typeof import("./window/panelZoomPreload.ts")).panelZoomBridge(ipcRenderer), ...(require("./updates/readySnoozePreload.ts") as typeof import("./updates/readySnoozePreload.ts")).readySnoozeBridge(ipcRenderer), ...(require("./window/savedDownloadsPreload.ts") as typeof import("./window/savedDownloadsPreload.ts")).savedDownloadsBridge(ipcRenderer), ...(require("./cua/autoStagePreload.ts") as typeof import("./cua/autoStagePreload.ts")).autoStageBridge(ipcRenderer), loginOffers: (require("./preview/loginOfferPreload.ts") as typeof import("./preview/loginOfferPreload.ts")).loginOfferBridge(ipcRenderer), docViewer: (require("./security/docViewerPreload.ts") as typeof import("./security/docViewerPreload.ts")).docViewerBridge(ipcRenderer) }),
  }),
);
