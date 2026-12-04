import type {
  DesktopBridge,
  DesktopPreviewCaptureEvent,
  DesktopPreviewOpenLinkEvent,
  DesktopPreviewCursorEvent,
  DesktopPreviewRecordingInputEvent,
  DesktopPreviewRecordingFrame,
  DesktopPreviewTabState,
  DesktopSnapShotEvent,
} from "@goat/contracts";
import {
  AnnotationVoiceEvent,
  DesktopWindowMaterialState,
  DesktopSshPreparationProgressEventSchema,
  DesktopPreviewSessionStackState,
  DesktopPenMembersState,
} from "@goat/contracts";
import * as Schema from "effect/Schema";
import * as Option from "effect/Option";
import { exposeClerkBridge } from "@clerk/electron/preload";
import { contextBridge, ipcRenderer, webFrame, webUtils } from "electron";

import * as IpcChannels from "./ipc/channels.ts";
import { mergeLegacyLocalStorage } from "./legacyLocalStorageMerge.ts";

const decodeWindowMaterialState = Schema.decodeUnknownOption(DesktopWindowMaterialState);
const decodeAnnotationVoiceEvent = Schema.decodeUnknownOption(AnnotationVoiceEvent);
const decodePenMembersState = Schema.decodeUnknownOption(DesktopPenMembersState);

const SNAP_SHOT_EVENT_TYPES = new Set([
  "requested",
  "started",
  "ready",
  "failed",
  "shortcut-changed",
]);
function isSnapShotEvent(value: unknown): value is DesktopSnapShotEvent {
  if (typeof value !== "object" || value === null) return false;
  const { type, id } = value as { type?: unknown; id?: unknown };
  return (
    typeof type === "string" &&
    SNAP_SHOT_EVENT_TYPES.has(type) &&
    (id === undefined || typeof id === "string")
  );
}

exposeClerkBridge({ passkeys: true });

// Runs before any app script reads localStorage. See DesktopLegacyLocalStorage.
try {
  const legacyItems: unknown = ipcRenderer.sendSync(IpcChannels.TAKE_LEGACY_LOCAL_STORAGE_CHANNEL);
  if (typeof legacyItems === "object" && legacyItems !== null) {
    if (mergeLegacyLocalStorage(window.localStorage, legacyItems as Record<string, string>)) {
      void ipcRenderer.invoke(IpcChannels.COMPLETE_LEGACY_LOCAL_STORAGE_CHANNEL);
    }
  }
} catch {}

// oxlint-disable-next-line goat/no-global-process-runtime -- Electron exposes the client platform in its sandboxed preload process.
const clientPlatform = process.platform;

if (clientPlatform === "darwin") {
  // Native buttons ignore Chromium zoom; reserve native points even after reload.
  const syncWindowControlInset = () => {
    document.documentElement.style.setProperty(
      "--desktop-window-controls-inset",
      `${90 / webFrame.getZoomFactor()}px`,
    );
  };
  window.addEventListener("DOMContentLoaded", syncWindowControlInset, { once: true });
  window.addEventListener("resize", syncWindowControlInset);
}

const syncHtmlFullscreen = () => {
  const element = document.fullscreenElement;
  // A preview guest's fullscreen surfaces here as its <webview>, which stays inside the window.
  void ipcRenderer.invoke(
    IpcChannels.SYNC_HTML_FULLSCREEN_CHANNEL,
    element !== null && element.tagName !== "WEBVIEW",
  );
};
// A reload or renderer crash never reports the old document's exit, so each document reports its start.
syncHtmlFullscreen();
document.addEventListener("fullscreenchange", syncHtmlFullscreen);

let primaryPasteEnabled = true;
try {
  primaryPasteEnabled =
    ipcRenderer.sendSync(IpcChannels.GET_PRIMARY_PASTE_ENABLED_CHANNEL) !== false;
} catch {}

if (!primaryPasteEnabled) {
  // Blink pastes the PRIMARY selection on a middle-click mouseup unless it is default-prevented.
  window.addEventListener(
    "mouseup",
    (event) => {
      if (event.button === 1) event.preventDefault();
    },
    true,
  );
}

function unwrapEnsureSshEnvironmentResult(
  result: unknown,
): Awaited<ReturnType<DesktopBridge["ensureSshEnvironment"]>> {
  if (
    typeof result === "object" &&
    result !== null &&
    "type" in result &&
    result.type === IpcChannels.SSH_PASSWORD_PROMPT_CANCELLED_RESULT
  ) {
    const message =
      "message" in result && typeof result.message === "string"
        ? result.message
        : "SSH authentication cancelled.";
    throw new Error(message);
  }
  return result as Awaited<ReturnType<DesktopBridge["ensureSshEnvironment"]>>;
}

const decodeSshPreparationProgress = Schema.decodeUnknownOption(
  DesktopSshPreparationProgressEventSchema,
);

contextBridge.exposeInMainWorld("desktopBridge", {
  previewSessionStack: {
    request: (input) => ipcRenderer.invoke(IpcChannels.PREVIEW_SESSION_STACK_CHANNEL, input),
    onState: (listener) => {
      const decode = Schema.decodeUnknownOption(DesktopPreviewSessionStackState);
      const handler = (_event: Electron.IpcRendererEvent, raw: unknown) => {
        const state = decode(raw);
        if (state._tag === "Some") listener(state.value);
      };
      ipcRenderer.on(IpcChannels.PREVIEW_SESSION_STACK_CHANNEL, handler);
      return () => ipcRenderer.removeListener(IpcChannels.PREVIEW_SESSION_STACK_CHANNEL, handler);
    },
  },
  getAppBranding: () => {
    const result = ipcRenderer.sendSync(IpcChannels.GET_APP_BRANDING_CHANNEL);
    if (typeof result !== "object" || result === null) {
      return null;
    }
    return result as ReturnType<DesktopBridge["getAppBranding"]>;
  },
  getRelayTelemetryEnabled: () =>
    ipcRenderer.sendSync(IpcChannels.GET_RELAY_TELEMETRY_ENABLED_CHANNEL) === true,
  getPathForFile: (file: File) => webUtils.getPathForFile(file),
  ...(clientPlatform === "darwin"
    ? {
        startFileDrag: (input: Parameters<NonNullable<DesktopBridge["startFileDrag"]>>[0]) =>
          ipcRenderer.invoke(IpcChannels.START_FILE_DRAG_CHANNEL, input),
      }
    : {}),
  getClientPlatform: () => clientPlatform,
  setNotificationBadge: (badge) =>
    ipcRenderer.invoke(IpcChannels.SET_NOTIFICATION_BADGE_CHANNEL, badge),
  onNotificationBadgeClear: (listener) => {
    const handler = () => listener();
    ipcRenderer.on(IpcChannels.SET_NOTIFICATION_BADGE_CHANNEL, handler);
    return () => ipcRenderer.removeListener(IpcChannels.SET_NOTIFICATION_BADGE_CHANNEL, handler);
  },
  setTrayMenu: (menu) => ipcRenderer.invoke(IpcChannels.SET_TRAY_MENU_CHANNEL, menu),
  onTrayAction: (listener) => {
    const decode = Schema.decodeUnknownOption(
      Schema.Union([
        Schema.Struct({
          kind: Schema.Literal("open-thread"),
          environmentId: Schema.String,
          threadId: Schema.String,
        }),
        Schema.Struct({ kind: Schema.Literal("new-thread") }),
        Schema.Struct({
          kind: Schema.Literal("stop-computer-use"),
          appId: Schema.NullOr(Schema.String.check(Schema.isNonEmpty(), Schema.isMaxLength(1024))),
        }),
        Schema.Struct({ kind: Schema.Literal("stop-all-computer-use") }),
      ]),
    );
    const handler = (_event: Electron.IpcRendererEvent, raw: unknown) => {
      const action = decode(raw);
      if (action._tag === "Some") listener(action.value);
    };
    ipcRenderer.on(IpcChannels.TRAY_ACTION_CHANNEL, handler);
    return () => ipcRenderer.removeListener(IpcChannels.TRAY_ACTION_CHANNEL, handler);
  },
  onTrackpadScrollBegin: (listener) => {
    const handler = () => listener();
    ipcRenderer.on(IpcChannels.TRACKPAD_SCROLL_BEGIN_CHANNEL, handler);
    return () => ipcRenderer.removeListener(IpcChannels.TRACKPAD_SCROLL_BEGIN_CHANNEL, handler);
  },
  onTrackpadScrollEnd: (listener) => {
    const handler = () => listener();
    ipcRenderer.on(IpcChannels.TRACKPAD_SCROLL_END_CHANNEL, handler);
    return () => ipcRenderer.removeListener(IpcChannels.TRACKPAD_SCROLL_END_CHANNEL, handler);
  },
  revealWindow: () => ipcRenderer.invoke(IpcChannels.REVEAL_WINDOW_CHANNEL),
  getPrimaryPasteEnabled: () => primaryPasteEnabled,
  getSystemLocale: () => {
    const result = ipcRenderer.sendSync(IpcChannels.GET_SYSTEM_LOCALE_CHANNEL);
    return typeof result === "string" ? result : null;
  },
  getLocalEnvironmentBootstraps: () => {
    const result = ipcRenderer.sendSync(IpcChannels.GET_LOCAL_ENVIRONMENT_BOOTSTRAPS_CHANNEL);
    if (!Array.isArray(result)) {
      return [];
    }
    return result as ReturnType<DesktopBridge["getLocalEnvironmentBootstraps"]>;
  },
  getLocalEnvironmentBearerToken: () =>
    ipcRenderer.invoke(IpcChannels.GET_LOCAL_ENVIRONMENT_BEARER_TOKEN_CHANNEL),
  getHostEnvironmentId: () => ipcRenderer.invoke(IpcChannels.GET_HOST_ENVIRONMENT_ID_CHANNEL),
  getLocalEnvironmentEnabled: () =>
    ipcRenderer.sendSync(IpcChannels.GET_LOCAL_ENVIRONMENT_ENABLED_CHANNEL) !== false,
  setLocalEnvironmentEnabled: (enabled) =>
    ipcRenderer.invoke(IpcChannels.SET_LOCAL_ENVIRONMENT_ENABLED_CHANNEL, enabled),
  getHeadlessServerAttachEnabled: () =>
    ipcRenderer.sendSync(IpcChannels.GET_HEADLESS_SERVER_ATTACH_ENABLED_CHANNEL) !== false,
  setHeadlessServerAttachEnabled: (enabled) =>
    ipcRenderer.invoke(IpcChannels.SET_HEADLESS_SERVER_ATTACH_ENABLED_CHANNEL, enabled),
  getClientSettings: () => ipcRenderer.invoke(IpcChannels.GET_CLIENT_SETTINGS_CHANNEL),
  setClientSettings: (settings) =>
    ipcRenderer.invoke(IpcChannels.SET_CLIENT_SETTINGS_CHANNEL, settings),
  requestSnapShotPermissions: (includeAccessibility) =>
    ipcRenderer.invoke(IpcChannels.REQUEST_SNAP_SHOT_PERMISSIONS_CHANNEL, includeAccessibility),
  getSnapShotState: () => ipcRenderer.invoke(IpcChannels.GET_SNAP_SHOT_STATE_CHANNEL),
  setupSnapShot: (action) => ipcRenderer.invoke(IpcChannels.SETUP_SNAP_SHOT_CHANNEL, action),
  previewSnapShotConfig: (request) =>
    ipcRenderer.invoke(IpcChannels.PREVIEW_SNAP_SHOT_CONFIG_CHANNEL, request),
  applySnapShotConfig: (id) => ipcRenderer.invoke(IpcChannels.APPLY_SNAP_SHOT_CONFIG_CHANNEL, id),
  checkSnapShotShortcut: (shortcut) =>
    ipcRenderer.invoke(IpcChannels.CHECK_SNAP_SHOT_SHORTCUT_CHANNEL, shortcut),
  setSnapShotShortcutSuppressed: (suppressed) =>
    ipcRenderer.invoke(IpcChannels.SET_SNAP_SHOT_SHORTCUT_SUPPRESSED_CHANNEL, suppressed),
  listPendingSnapShots: () => ipcRenderer.invoke(IpcChannels.LIST_PENDING_SNAP_SHOTS_CHANNEL),
  readSnapShot: (id) => ipcRenderer.invoke(IpcChannels.READ_SNAP_SHOT_CHANNEL, id),
  setSnapShotAnimationDestination: (destination) =>
    ipcRenderer.invoke(IpcChannels.SET_SNAP_SHOT_ANIMATION_DESTINATION_CHANNEL, destination),
  dismissSnapShotAnimation: (id) =>
    ipcRenderer.invoke(IpcChannels.DISMISS_SNAP_SHOT_ANIMATION_CHANNEL, id),
  acknowledgeSnapShot: (id) => ipcRenderer.invoke(IpcChannels.ACKNOWLEDGE_SNAP_SHOT_CHANNEL, id),
  getConnectionCatalog: () => ipcRenderer.invoke(IpcChannels.GET_CONNECTION_CATALOG_CHANNEL),
  setConnectionCatalog: (catalog, expectedCatalog) =>
    ipcRenderer.invoke(IpcChannels.SET_CONNECTION_CATALOG_CHANNEL, { catalog, expectedCatalog }),
  getConnectionCatalogUnreadable: () =>
    ipcRenderer.invoke(IpcChannels.GET_CONNECTION_CATALOG_UNREADABLE_CHANNEL),
  clearConnectionCatalog: () => ipcRenderer.invoke(IpcChannels.CLEAR_CONNECTION_CATALOG_CHANNEL),
  discoverSshHosts: () => ipcRenderer.invoke(IpcChannels.DISCOVER_SSH_HOSTS_CHANNEL),
  getPenMembers: () => ipcRenderer.invoke(IpcChannels.GET_PEN_MEMBERS_CHANNEL),
  onPenMembersChanged: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, raw: unknown) => {
      const state = decodePenMembersState(raw);
      if (state._tag === "Some") listener(state.value);
    };
    ipcRenderer.on(IpcChannels.PEN_MEMBERS_CHANGED_CHANNEL, wrappedListener);
    return () => {
      ipcRenderer.removeListener(IpcChannels.PEN_MEMBERS_CHANGED_CHANNEL, wrappedListener);
    };
  },
  issuePenMemberSession: (target, penNodeId) =>
    ipcRenderer.invoke(IpcChannels.ISSUE_PEN_MEMBER_SESSION_CHANNEL, { target, penNodeId }),
  resolveSshHost: (alias) => ipcRenderer.invoke(IpcChannels.RESOLVE_SSH_HOST_CHANNEL, alias),
  supportsSshEnvironmentProgress: true,
  supportsSshPreparationPhases: true,
  ensureSshEnvironment: async (target, options) => {
    // @effect-diagnostics-next-line cryptoRandomUUID:off - request IDs use Chromium's secure randomness in the sandboxed preload
    const requestId = crypto.randomUUID();
    const { onHostAnswered, onPreparationProgress, caller, attemptContext, ...ensureOptions } =
      options ?? {};
    const answered = (_event: Electron.IpcRendererEvent, id: unknown) => {
      if (id === requestId) {
        ipcRenderer.removeListener(IpcChannels.SSH_ENVIRONMENT_ANSWERED_CHANNEL, answered);
        try {
          onHostAnswered?.();
        } catch {
          // Observer failure must not change the native request's result.
        }
      }
    };
    const progress = (_event: Electron.IpcRendererEvent, value: unknown) => {
      const decoded = decodeSshPreparationProgress(value);
      if (decoded._tag === "None" || decoded.value.requestId !== requestId) return;
      const { requestId: _requestId, ...preparation } = decoded.value;
      try {
        onPreparationProgress?.(preparation);
      } catch {
        // A listener can disappear while the manager finishes shared work.
      }
    };
    ipcRenderer.on(IpcChannels.SSH_ENVIRONMENT_ANSWERED_CHANNEL, answered);
    try {
      ipcRenderer.on(IpcChannels.SSH_ENVIRONMENT_PROGRESS_CHANNEL, progress);
      return unwrapEnsureSshEnvironmentResult(
        await ipcRenderer.invoke(IpcChannels.ENSURE_SSH_ENVIRONMENT_CHANNEL, {
          requestId,
          target,
          ...(options === undefined ? {} : { options: ensureOptions }),
          ...(caller === undefined ? {} : { caller }),
          ...(attemptContext === undefined ? {} : { attemptContext }),
        }),
      );
    } finally {
      ipcRenderer.removeListener(IpcChannels.SSH_ENVIRONMENT_ANSWERED_CHANNEL, answered);
      ipcRenderer.removeListener(IpcChannels.SSH_ENVIRONMENT_PROGRESS_CHANNEL, progress);
    }
  },
  // The main-process handlers encode these results with the SshHostResult schema.
  getSshHostStatus: (target) => ipcRenderer.invoke(IpcChannels.SSH_HOST_STATUS_CHANNEL, { target }),
  updateSshRuntime: (target, mode) =>
    ipcRenderer.invoke(IpcChannels.SSH_RUNTIME_UPDATE_CHANNEL, {
      target,
      ...(mode === undefined ? {} : { mode }),
    }),
  disconnectSshEnvironment: (target) =>
    ipcRenderer.invoke(IpcChannels.DISCONNECT_SSH_ENVIRONMENT_CHANNEL, target),
  fetchSshEnvironmentDescriptor: (httpBaseUrl) =>
    ipcRenderer.invoke(IpcChannels.FETCH_SSH_ENVIRONMENT_DESCRIPTOR_CHANNEL, { httpBaseUrl }),
  bootstrapSshBearerSession: (httpBaseUrl, credential) =>
    ipcRenderer.invoke(IpcChannels.BOOTSTRAP_SSH_BEARER_SESSION_CHANNEL, {
      httpBaseUrl,
      credential,
    }),
  fetchSshSessionState: (httpBaseUrl, bearerToken) =>
    ipcRenderer.invoke(IpcChannels.FETCH_SSH_SESSION_STATE_CHANNEL, { httpBaseUrl, bearerToken }),
  issueSshWebSocketTicket: (httpBaseUrl, bearerToken) =>
    ipcRenderer.invoke(IpcChannels.ISSUE_SSH_WEBSOCKET_TOKEN_CHANNEL, { httpBaseUrl, bearerToken }),
  onSshPasswordPrompt: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, request: unknown) => {
      if (typeof request !== "object" || request === null) return;
      listener(request as Parameters<typeof listener>[0]);
    };

    ipcRenderer.on(IpcChannels.SSH_PASSWORD_PROMPT_CHANNEL, wrappedListener);
    return () => {
      ipcRenderer.removeListener(IpcChannels.SSH_PASSWORD_PROMPT_CHANNEL, wrappedListener);
    };
  },
  onSshPasswordPromptSettled: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, requestId: unknown) => {
      if (typeof requestId !== "string") return;
      listener(requestId);
    };

    ipcRenderer.on(IpcChannels.SSH_PASSWORD_PROMPT_SETTLED_CHANNEL, wrappedListener);
    return () => {
      ipcRenderer.removeListener(IpcChannels.SSH_PASSWORD_PROMPT_SETTLED_CHANNEL, wrappedListener);
    };
  },
  resolveSshPasswordPrompt: (requestId, password) =>
    ipcRenderer.invoke(IpcChannels.RESOLVE_SSH_PASSWORD_PROMPT_CHANNEL, { requestId, password }),
  getServerExposureState: () => ipcRenderer.invoke(IpcChannels.GET_SERVER_EXPOSURE_STATE_CHANNEL),
  setServerExposureMode: (mode) =>
    ipcRenderer.invoke(IpcChannels.SET_SERVER_EXPOSURE_MODE_CHANNEL, mode),
  setTailscaleServeEnabled: (input) =>
    ipcRenderer.invoke(IpcChannels.SET_TAILSCALE_SERVE_ENABLED_CHANNEL, input),
  getAdvertisedEndpoints: () => ipcRenderer.invoke(IpcChannels.GET_ADVERTISED_ENDPOINTS_CHANNEL),
  getWslState: () => ipcRenderer.invoke(IpcChannels.GET_WSL_STATE_CHANNEL),
  setWslBackendEnabled: (enabled) =>
    ipcRenderer.invoke(IpcChannels.SET_WSL_BACKEND_ENABLED_CHANNEL, enabled),
  setWslDistro: (distro) => ipcRenderer.invoke(IpcChannels.SET_WSL_DISTRO_CHANNEL, distro),
  setWslOnly: (enabled) => ipcRenderer.invoke(IpcChannels.SET_WSL_ONLY_CHANNEL, enabled),
  pickFolder: (options) => ipcRenderer.invoke(IpcChannels.PICK_FOLDER_CHANNEL, options),
  toLocalBackendPath: (backendId, path) =>
    ipcRenderer.invoke(IpcChannels.TO_LOCAL_BACKEND_PATH_CHANNEL, { backendId, path }),
  pickProjectFavicon: (initialPath) =>
    ipcRenderer.invoke(IpcChannels.PICK_PROJECT_FAVICON_CHANNEL, initialPath),
  pickThemeFiles: () => ipcRenderer.invoke(IpcChannels.PICK_THEME_FILES_CHANNEL, undefined),
  setTheme: (theme) => ipcRenderer.invoke(IpcChannels.SET_THEME_CHANNEL, theme),
  showContextMenu: (items, position, source) =>
    ipcRenderer.invoke(IpcChannels.CONTEXT_MENU_CHANNEL, {
      items,
      ...(position === undefined ? {} : { position }),
      ...(source === undefined ? {} : { source }),
    }),
  receiveProviderAuthCallback: (url: string) =>
    ipcRenderer.invoke(IpcChannels.RECEIVE_PROVIDER_AUTH_CALLBACK_CHANNEL, url),
  cancelProviderAuthCallback: (url: string) =>
    ipcRenderer.invoke(IpcChannels.CANCEL_PROVIDER_AUTH_CALLBACK_CHANNEL, url),
  openExternal: (url: string) => ipcRenderer.invoke(IpcChannels.OPEN_EXTERNAL_CHANNEL, url),
  restartCuaDriver: () => ipcRenderer.invoke(IpcChannels.RESTART_CUA_DRIVER_CHANNEL, undefined),
  verifyCuaDriver: () => ipcRenderer.invoke(IpcChannels.VERIFY_CUA_DRIVER_CHANNEL, undefined),
  checkCuaGrants: () => ipcRenderer.invoke(IpcChannels.CHECK_CUA_GRANTS_CHANNEL, undefined),
  openCuaPermissionGuide: (pane: string) =>
    ipcRenderer.invoke(IpcChannels.OPEN_CUA_PERMISSION_GUIDE_CHANNEL, pane),
  relaunchForCuaGrants: () =>
    ipcRenderer.invoke(IpcChannels.RELAUNCH_FOR_CUA_GRANTS_CHANNEL, undefined),
  revealCuaGrantTarget: () =>
    ipcRenderer.invoke(IpcChannels.REVEAL_CUA_GRANT_TARGET_CHANNEL, undefined),
  checkSystemPermission: (pane: string) =>
    ipcRenderer.invoke(IpcChannels.CHECK_SYSTEM_PERMISSION_CHANNEL, pane),
  openSystemSettings: (pane: string) =>
    ipcRenderer.invoke(IpcChannels.OPEN_SYSTEM_SETTINGS_CHANNEL, pane),
  requestMicrophoneAccess: () =>
    ipcRenderer.invoke(IpcChannels.REQUEST_MICROPHONE_ACCESS_CHANNEL, undefined),
  restartAudioService: () =>
    ipcRenderer.invoke(IpcChannels.RESTART_AUDIO_SERVICE_CHANNEL, undefined),
  probeRemoteEditors: () => ipcRenderer.invoke(IpcChannels.PROBE_REMOTE_EDITORS_CHANNEL, undefined),
  pasteAsText: () => ipcRenderer.invoke(IpcChannels.PASTE_AS_TEXT_CHANNEL, undefined),
  onMenuAction: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, action: unknown) => {
      if (typeof action !== "string") return;
      listener(action);
    };

    ipcRenderer.on(IpcChannels.MENU_ACTION_CHANNEL, wrappedListener);
    return () => {
      ipcRenderer.removeListener(IpcChannels.MENU_ACTION_CHANNEL, wrappedListener);
    };
  },
  onSnapShotEvent: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, event: unknown) => {
      if (!isSnapShotEvent(event)) return;
      listener(event);
    };

    ipcRenderer.on(IpcChannels.SNAP_SHOT_EVENT_CHANNEL, wrappedListener);
    return () => {
      ipcRenderer.removeListener(IpcChannels.SNAP_SHOT_EVENT_CHANNEL, wrappedListener);
    };
  },
  onSystemWake: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, wake: unknown) => {
      if (typeof wake !== "object" || wake === null || !("reason" in wake)) return;
      if (wake.reason !== "suspend" && wake.reason !== "resume" && wake.reason !== "unlock-screen")
        return;
      const asleepMs = "asleepMs" in wake ? wake.asleepMs : null;
      listener({
        reason: wake.reason,
        asleepMs: typeof asleepMs === "number" && Number.isFinite(asleepMs) ? asleepMs : null,
      });
    };

    ipcRenderer.on(IpcChannels.SYSTEM_WAKE_CHANNEL, wrappedListener);
    return () => {
      ipcRenderer.removeListener(IpcChannels.SYSTEM_WAKE_CHANNEL, wrappedListener);
    };
  },
  onQuitShortcut: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, hint: unknown) => {
      if (typeof hint !== "object" || hint === null || !("state" in hint)) return;
      if (hint.state === "up") {
        listener({ state: "up" });
        return;
      }
      if (
        hint.state === "down" &&
        "mode" in hint &&
        (hint.mode === "hold" || hint.mode === "double-click")
      ) {
        listener({ state: "down", mode: hint.mode });
      }
    };

    ipcRenderer.on(IpcChannels.QUIT_SHORTCUT_CHANNEL, wrappedListener);
    return () => {
      ipcRenderer.removeListener(IpcChannels.QUIT_SHORTCUT_CHANNEL, wrappedListener);
    };
  },
  getWindowMaterialState: async () => {
    const decoded = decodeWindowMaterialState(
      await ipcRenderer.invoke(IpcChannels.GET_WINDOW_MATERIAL_STATE_CHANNEL),
    );
    if (Option.isNone(decoded)) throw new Error("Invalid desktop window material state.");
    return decoded.value;
  },
  onWindowMaterialStateChanged: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, value: unknown) => {
      const decoded = decodeWindowMaterialState(value);
      if (Option.isSome(decoded)) listener(decoded.value);
    };
    ipcRenderer.on(IpcChannels.WINDOW_MATERIAL_STATE_CHANNEL, wrappedListener);
    return () =>
      ipcRenderer.removeListener(IpcChannels.WINDOW_MATERIAL_STATE_CHANNEL, wrappedListener);
  },
  relaunchForWindowMaterial: () =>
    ipcRenderer.invoke(IpcChannels.RELAUNCH_FOR_WINDOW_MATERIAL_CHANNEL, undefined),
  getWindowFullscreenState: () =>
    ipcRenderer.sendSync(IpcChannels.GET_WINDOW_FULLSCREEN_STATE_CHANNEL) === true,
  setRoomFilePreviewOpen: (open) =>
    ipcRenderer.send(IpcChannels.ROOM_FILE_PREVIEW_WIDTH_CHANNEL, open),
  getWindowZoomFactor: () => webFrame.getZoomFactor(),
  onWindowFullscreenStateChange: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, fullscreen: unknown) => {
      if (typeof fullscreen !== "boolean") return;
      listener(fullscreen);
    };

    ipcRenderer.on(IpcChannels.WINDOW_FULLSCREEN_STATE_CHANNEL, wrappedListener);
    return () => {
      ipcRenderer.removeListener(IpcChannels.WINDOW_FULLSCREEN_STATE_CHANNEL, wrappedListener);
    };
  },
  getUpdateState: () => ipcRenderer.invoke(IpcChannels.UPDATE_GET_STATE_CHANNEL),
  setUpdateChannel: (channel) =>
    ipcRenderer.invoke(IpcChannels.UPDATE_SET_CHANNEL_CHANNEL, channel),
  setUpdateInstallPolicy: (policy) =>
    ipcRenderer.invoke(IpcChannels.UPDATE_SET_INSTALL_POLICY_CHANNEL, policy),
  checkForUpdate: () => ipcRenderer.invoke(IpcChannels.UPDATE_CHECK_CHANNEL),
  downloadUpdate: () => ipcRenderer.invoke(IpcChannels.UPDATE_DOWNLOAD_CHANNEL),
  installUpdate: () => ipcRenderer.invoke(IpcChannels.UPDATE_INSTALL_CHANNEL),
  cliCommand: {
    getState: () => ipcRenderer.invoke(IpcChannels.CLI_COMMAND_GET_STATE_CHANNEL),
    install: () => ipcRenderer.invoke(IpcChannels.CLI_COMMAND_INSTALL_CHANNEL),
    uninstall: () => ipcRenderer.invoke(IpcChannels.CLI_COMMAND_UNINSTALL_CHANNEL),
  },
  onUpdateState: (listener) => {
    const wrappedListener = (_event: Electron.IpcRendererEvent, state: unknown) => {
      if (typeof state !== "object" || state === null) return;
      listener(state as Parameters<typeof listener>[0]);
    };

    ipcRenderer.on(IpcChannels.UPDATE_STATE_CHANNEL, wrappedListener);
    return () => {
      ipcRenderer.removeListener(IpcChannels.UPDATE_STATE_CHANNEL, wrappedListener);
    };
  },
  webLinks: {
    setReady: (ready) => ipcRenderer.invoke(IpcChannels.WEB_LINK_READY_CHANNEL, ready),
    onOpen: (listener) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, url: unknown) => {
        if (typeof url === "string") listener(url);
      };
      ipcRenderer.on(IpcChannels.WEB_LINK_OPEN_CHANNEL, wrappedListener);
      return () => {
        ipcRenderer.removeListener(IpcChannels.WEB_LINK_OPEN_CHANNEL, wrappedListener);
      };
    },
  },
  appActivation: {
    setReady: (ready) =>
      ipcRenderer.invoke(IpcChannels.DESKTOP_APP_ACTIVATION_READY_CHANNEL, ready),
    complete: (response) =>
      ipcRenderer.invoke(IpcChannels.DESKTOP_APP_ACTIVATION_COMPLETE_CHANNEL, response),
    onRequest: (listener) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, request: unknown) => {
        if (typeof request !== "object" || request === null) return;
        listener(request as Parameters<typeof listener>[0]);
      };
      ipcRenderer.on(IpcChannels.DESKTOP_APP_ACTIVATION_REQUEST_CHANNEL, wrappedListener);
      return () => {
        ipcRenderer.removeListener(
          IpcChannels.DESKTOP_APP_ACTIVATION_REQUEST_CHANNEL,
          wrappedListener,
        );
      };
    },
  },
  preview: {
    setForwardedShortcuts: (shortcuts) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_SET_FORWARDED_SHORTCUTS_CHANNEL, shortcuts),
    createTab: (tabId, defaults) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_CREATE_TAB_CHANNEL, {
        tabId,
        zoomFactor: defaults?.zoomFactor,
        serverTab: defaults?.serverTab,
        colorScheme: defaults?.colorScheme,
      }),
    closeTab: (tabId) => ipcRenderer.invoke(IpcChannels.PREVIEW_CLOSE_TAB_CHANNEL, { tabId }),
    registerWebview: (tabId, webContentsId, reportCaptureDraw) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_REGISTER_WEBVIEW_CHANNEL, {
        tabId,
        webContentsId,
        ...(reportCaptureDraw === true ? { reportCaptureDraw } : {}),
      }),
    navigate: (tabId, url) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_NAVIGATE_CHANNEL, { tabId, url }),
    goBack: (tabId) => ipcRenderer.invoke(IpcChannels.PREVIEW_GO_BACK_CHANNEL, { tabId }),
    goForward: (tabId) => ipcRenderer.invoke(IpcChannels.PREVIEW_GO_FORWARD_CHANNEL, { tabId }),
    refresh: (tabId) => ipcRenderer.invoke(IpcChannels.PREVIEW_REFRESH_CHANNEL, { tabId }),
    stopLoading: (tabId) => ipcRenderer.invoke(IpcChannels.PREVIEW_STOP_LOADING_CHANNEL, { tabId }),
    zoomIn: (tabId) => ipcRenderer.invoke(IpcChannels.PREVIEW_ZOOM_IN_CHANNEL, { tabId }),
    zoomOut: (tabId) => ipcRenderer.invoke(IpcChannels.PREVIEW_ZOOM_OUT_CHANNEL, { tabId }),
    resetZoom: (tabId) => ipcRenderer.invoke(IpcChannels.PREVIEW_RESET_ZOOM_CHANNEL, { tabId }),
    setZoomFactor: (tabId, zoomFactor) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_SET_ZOOM_FACTOR_CHANNEL, { tabId, zoomFactor }),
    findInPage: (input) => ipcRenderer.invoke(IpcChannels.PREVIEW_FIND_CHANNEL, input),
    stopFindInPage: (tabId) => ipcRenderer.invoke(IpcChannels.PREVIEW_STOP_FIND_CHANNEL, { tabId }),
    onFindResult: (listener) => {
      const wrapped = (_event: Electron.IpcRendererEvent, result: Parameters<typeof listener>[0]) =>
        listener(result);
      ipcRenderer.on(IpcChannels.PREVIEW_FIND_RESULT_CHANNEL, wrapped);
      return () => ipcRenderer.removeListener(IpcChannels.PREVIEW_FIND_RESULT_CHANNEL, wrapped);
    },
    hardReload: (tabId) => ipcRenderer.invoke(IpcChannels.PREVIEW_HARD_RELOAD_CHANNEL, { tabId }),
    setColorScheme: (tabId, colorScheme) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_SET_COLOR_SCHEME_CHANNEL, { tabId, colorScheme }),
    setAudioMuted: (tabId, audioMuted) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_SET_AUDIO_MUTED_CHANNEL, { tabId, audioMuted }),
    setShown: (tabId, shown) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_SET_SHOWN_CHANNEL, { tabId, shown }),
    setCaptureDrawn: (tabId, webContentsId, drawn) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_SET_CAPTURE_DRAWN_CHANNEL, {
        tabId,
        webContentsId,
        drawn,
      }),
    openDevTools: (tabId) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_OPEN_DEVTOOLS_CHANNEL, { tabId }),
    listBrowserProfileOrigins: (environmentId, profileId) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_IMPORT_ORIGINS_CHANNEL, { environmentId, profileId }),
    listBrowserImportSources: () => ipcRenderer.invoke(IpcChannels.PREVIEW_IMPORT_SOURCES_CHANNEL),
    importBrowserCookies: (input) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_IMPORT_COOKIES_CHANNEL, input),
    clearCookies: (environmentId, profileId) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_CLEAR_COOKIES_CHANNEL, { environmentId, profileId }),
    clearCache: (environmentId, profileId) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_CLEAR_CACHE_CHANNEL, { environmentId, profileId }),
    getPreviewConfig: (environmentId, profileId) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_GET_CONFIG_CHANNEL, { environmentId, profileId }),
    setAnnotationTheme: (theme) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_SET_ANNOTATION_THEME_CHANNEL, { theme }),
    setAnnotationSendEnabled: (tabId, enabled) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_SET_ANNOTATION_SEND_ENABLED_CHANNEL, {
        tabId,
        enabled,
      }),
    pickElement: (tabId, voice) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_PICK_ELEMENT_CHANNEL, {
        tabId,
        ...(voice ? { voice } : {}),
      }),
    annotationVoice: {
      onEvent: (listener) => {
        const onEvent = (_event: Electron.IpcRendererEvent, tabId: unknown, value: unknown) => {
          const decoded = decodeAnnotationVoiceEvent(value);
          if (typeof tabId === "string" && Option.isSome(decoded)) listener(tabId, decoded.value);
        };
        ipcRenderer.on(IpcChannels.PREVIEW_ANNOTATION_VOICE_EVENT_CHANNEL, onEvent);
        return () => ipcRenderer.off(IpcChannels.PREVIEW_ANNOTATION_VOICE_EVENT_CHANNEL, onEvent);
      },
      update: (state) =>
        ipcRenderer.invoke(IpcChannels.PREVIEW_ANNOTATION_VOICE_STATE_CHANNEL, state),
    },
    cancelPickElement: (tabId) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_CANCEL_PICK_ELEMENT_CHANNEL, { tabId }),
    captureScreenshot: (tabId) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_CAPTURE_SCREENSHOT_CHANNEL, { tabId }),
    revealArtifact: (path) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_REVEAL_ARTIFACT_CHANNEL, { path }),
    copyArtifactToClipboard: (path) =>
      ipcRenderer.invoke(IpcChannels.PREVIEW_COPY_ARTIFACT_CHANNEL, { path }),
    pictureInPicture: {
      open: (tabId) =>
        ipcRenderer.invoke(IpcChannels.PREVIEW_PICTURE_IN_PICTURE_OPEN_CHANNEL, { tabId }),
      close: (tabId) =>
        ipcRenderer.invoke(IpcChannels.PREVIEW_PICTURE_IN_PICTURE_CLOSE_CHANNEL, { tabId }),
    },
    recording: {
      onInput: (listener) => {
        const wrappedListener = (_event: Electron.IpcRendererEvent, event: unknown) => {
          if (typeof event !== "object" || event === null) return;
          listener(event as DesktopPreviewRecordingInputEvent);
        };
        ipcRenderer.on(IpcChannels.PREVIEW_RECORDING_INPUT_CHANNEL, wrappedListener);
        return () =>
          ipcRenderer.removeListener(IpcChannels.PREVIEW_RECORDING_INPUT_CHANNEL, wrappedListener);
      },
      startScreencast: (tabId) =>
        ipcRenderer.invoke(IpcChannels.PREVIEW_RECORDING_START_CHANNEL, { tabId }),
      stopScreencast: (tabId) =>
        ipcRenderer.invoke(IpcChannels.PREVIEW_RECORDING_STOP_CHANNEL, { tabId }),
      save: (tabId, mimeType, data) =>
        ipcRenderer.invoke(IpcChannels.PREVIEW_RECORDING_SAVE_CHANNEL, {
          tabId,
          mimeType,
          data,
        }),
      onFrame: (listener) => {
        const wrappedListener = (_event: Electron.IpcRendererEvent, frame: unknown) => {
          if (typeof frame !== "object" || frame === null) return;
          listener(frame as DesktopPreviewRecordingFrame);
        };
        ipcRenderer.on(IpcChannels.PREVIEW_RECORDING_FRAME_CHANNEL, wrappedListener);
        return () =>
          ipcRenderer.removeListener(IpcChannels.PREVIEW_RECORDING_FRAME_CHANNEL, wrappedListener);
      },
    },
    onStateChange: (listener) => {
      const wrappedListener = (
        _event: Electron.IpcRendererEvent,
        tabId: unknown,
        state: unknown,
      ) => {
        if (typeof tabId !== "string" || typeof state !== "object" || state === null) return;
        listener(tabId, state as DesktopPreviewTabState);
      };
      ipcRenderer.on(IpcChannels.PREVIEW_STATE_CHANGE_CHANNEL, wrappedListener);
      return () =>
        ipcRenderer.removeListener(IpcChannels.PREVIEW_STATE_CHANGE_CHANNEL, wrappedListener);
    },
    onPointerEvent: (listener) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, pointerEvent: unknown) => {
        if (typeof pointerEvent !== "object" || pointerEvent === null) return;
        listener(pointerEvent as DesktopPreviewCursorEvent);
      };
      ipcRenderer.on(IpcChannels.PREVIEW_POINTER_EVENT_CHANNEL, wrappedListener);
      return () =>
        ipcRenderer.removeListener(IpcChannels.PREVIEW_POINTER_EVENT_CHANNEL, wrappedListener);
    },
    onServerTabCapture: (listener) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, captureEvent: unknown) => {
        if (typeof captureEvent !== "object" || captureEvent === null) return;
        listener(captureEvent as DesktopPreviewCaptureEvent);
      };
      ipcRenderer.on(IpcChannels.PREVIEW_SERVER_TAB_CAPTURE_CHANNEL, wrappedListener);
      return () =>
        ipcRenderer.removeListener(IpcChannels.PREVIEW_SERVER_TAB_CAPTURE_CHANNEL, wrappedListener);
    },
    onOpenLink: (listener) => {
      const wrappedListener = (_event: Electron.IpcRendererEvent, linkEvent: unknown) => {
        if (typeof linkEvent !== "object" || linkEvent === null) return;
        listener(linkEvent as DesktopPreviewOpenLinkEvent);
      };
      ipcRenderer.on(IpcChannels.PREVIEW_OPEN_LINK_CHANNEL, wrappedListener);
      return () =>
        ipcRenderer.removeListener(IpcChannels.PREVIEW_OPEN_LINK_CHANNEL, wrappedListener);
    },
  },
} satisfies DesktopBridge);
