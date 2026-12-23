import { desktopText } from "../i18n/desktopText.ts";
// Permission handlers of the one guest session "persist:goat2-browser": GOAT v1 @ 916b5ccc1b2
// apps/desktop/src/preview/BrowserSession.ts:44-83 (ALLOWED_PREVIEW_PERMISSIONS, NEVER_EXTERNAL_PROTOCOLS,
// externalProtocolPromptUrl), :123-138 (truncateForPrompt, permissionOrigin), :376-396 (confirmOpenExternal),
// :657-847 (per-origin decisions, confirmOriginPermission, confirmMedia, setPermissionRequestHandler,
// setPermissionCheckHandler) and BrowserSessionMedia.ts:1-55, adapted to plain TypeScript with an injected port.
// GOAT 2 uses a non-modal per-origin permission dock bridge (createBrowserPermissionDockBridge) with 3-way
// decisions ("allow-once" | "allow-origin" | "block") instead of modal dialogs.
import { randomUUID } from "node:crypto";

export type MediaDevice = "camera" | "microphone";

export type BrowserPermissionDecision = "allow-once" | "allow-origin" | "block";
export type BrowserPermissionKind = "clipboard-read" | "geolocation" | "media" | "openExternal";
export type BrowserPermissionChoice = BrowserPermissionDecision;
export type BrowserPermissionResponseDecision = BrowserPermissionDecision | "dismiss";
export type BrowserPermissionSettledReason =
  | BrowserPermissionDecision
  | "dismiss"
  | "timeout"
  | "requester-closed"
  | "destroyed";

export interface BrowserPermissionRequest {
  readonly requestId: string;
  readonly kind: BrowserPermissionKind;
  readonly origin: string;
  readonly message: string;
  readonly detail?: string;
  readonly mediaDevices?: ReadonlyArray<MediaDevice>;
  readonly externalUrl?: string;
  readonly choices: ReadonlyArray<BrowserPermissionChoice>;
  readonly webContentsId: number | null;
  readonly createdAt: number;
}

export interface BrowserPermissionSettledEvent {
  readonly requestId: string;
  readonly reason: BrowserPermissionSettledReason;
}

export const mediaDeviceFor = (mediaType: string | undefined): MediaDevice | null =>
  mediaType === "video" ? "camera" : mediaType === "audio" ? "microphone" : null;

export const mediaRequestMessage = (devices: ReadonlyArray<MediaDevice>, origin: string): string =>
  devices.length === 2
    ? desktopText("permissionCameraMicrophone", { origin })
    : devices[0] === "microphone"
      ? desktopText("permissionMicrophone", { origin })
      : desktopText("permissionCamera", { origin });

export const mediaBlockedMessage = (devices: ReadonlyArray<MediaDevice>): string =>
  devices.length === 2
    ? desktopText("permissionBlockedCameraMicrophone")
    : devices[0] === "microphone"
      ? desktopText("permissionBlockedMicrophone")
      : desktopText("permissionBlockedCamera");

// Electron's clipboard API uses clipboard-sanitized-write and checks both permission handlers.
export const ALLOWED_PREVIEW_PERMISSIONS: ReadonlySet<string> = new Set([
  "clipboard-sanitized-write",
  // `DesktopWindow` confines fullscreen to the preview webview.
  "fullscreen",
  "pointerLock",
  // Loopback requests already succeed in Electron 44; permission-aware widgets query first.
  "loopback-network",
  // Deliberately NOT local-fonts: preview sessions run untrusted web content,
  // and silently granting it would hand every page the user's installed-font
  // fingerprint (and font file bytes via FontData.blob()).
  // Deliberately NOT notifications: a page could post OS notifications branded
  // as GOAT. GOAT's own come from the app window on the default session.
]);

/**
 * Never granted while an agent controls the tab, whatever a person allowed for the origin in their own tabs, and never
 * asked: a page could take the screen, the pointer or the Escape key unattended, read or replace the person's clipboard,
 * learn their location, open a capture device or start another app.
 */
export const AGENT_DENIED_PERMISSIONS: ReadonlySet<string> = new Set([
  "fullscreen",
  "automatic-fullscreen",
  "pointerLock",
  "keyboardLock",
  "clipboard-read",
  "clipboard-sanitized-write",
  "geolocation",
  "media",
  "openExternal",
]);

/**
 * Permissions a cross-origin subframe of a person's page may hold. Electron checks those with no contents, only the
 * embedding origin, so that origin decides whose tab it is.
 */
const SUBFRAME_CHECKED_PERMISSIONS: ReadonlySet<string> = new Set([
  "clipboard-read",
  "clipboard-sanitized-write",
  "geolocation",
  "media",
]);

/** Denied log lines remembered, so a page that keeps asking logs once per permission and origin. */
const MAX_LOGGED_AGENT_DENIALS = 256;

const NEVER_EXTERNAL_PROTOCOLS: ReadonlySet<string> = new Set([
  "about:",
  "blob:",
  "chrome:",
  "data:",
  "devtools:",
  "file:",
  "filesystem:",
  "goat:",
  "goat-thread:",
  "goat2:",
  "goat2-dev:",
  "goat2-doc-viewer:",
  "goat2-nightly:",
  "goat2-preview:",
  "goat2-local-preview:",
  "http:",
  "https:",
  "javascript:",
  "view-source:",
]);

const externalProtocolPromptUrl = (rawUrl: string | undefined): string | null => {
  if (!rawUrl) return null;
  try {
    const url = new URL(rawUrl);
    return NEVER_EXTERNAL_PROTOCOLS.has(url.protocol) ? null : url.href;
  } catch {
    return null;
  }
};

const MAX_PROMPT_URL_LENGTH = 300;

const truncateForPrompt = (text: string): string =>
  text.length > MAX_PROMPT_URL_LENGTH ? `${text.slice(0, MAX_PROMPT_URL_LENGTH)}…` : text;

const permissionOrigin = (rawUrl: string | undefined): string | null => {
  if (!rawUrl) return null;
  try {
    const { origin } = new URL(rawUrl);
    return origin === "null" ? null : origin;
  } catch {
    return null;
  }
};

export interface PermissionPrompt {
  readonly kind: BrowserPermissionKind;
  readonly origin: string;
  readonly canRememberOrigin: boolean;
  readonly mediaDevices?: ReadonlyArray<MediaDevice>;
  readonly externalUrl?: string;
  readonly buttons: readonly [allow: string, deny: string];
  readonly message: string;
  readonly detail?: string;
}

export type PromptPermissionAnswer = BrowserPermissionDecision | boolean | undefined;

/** Settles with `undefined` when the user gave no answer / dismissed the prompt. */
export type PromptPermission = (
  requester: Electron.WebContents | null,
  prompt: PermissionPrompt,
  callback: (answer: PromptPermissionAnswer) => void,
) => void;

const normalizePromptAnswer = (answer: PromptPermissionAnswer): BrowserPermissionDecision | undefined => {
  if (answer === true) return "allow-origin";
  if (answer === false) return "block";
  return answer;
};

export interface BrowserPermissionDockBridgeOptions {
  readonly hasDockListener?: () => boolean;
  readonly onRequest?: (request: BrowserPermissionRequest) => void;
  readonly onSettled?: (event: BrowserPermissionSettledEvent) => void;
  readonly timeoutMs?: number;
  readonly maxPending?: number;
  readonly maxPendingPerOrigin?: number;
  readonly randomId?: () => string;
  readonly now?: () => number;
  readonly setTimeout?: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimeout?: (handle: unknown) => void;
}

export interface BrowserPermissionDockBridge {
  readonly promptPermission: PromptPermission;
  readonly respond: (requestId: string, decision: BrowserPermissionResponseDecision) => boolean;
  readonly listPending: () => ReadonlyArray<BrowserPermissionRequest>;
  readonly cancelPending: () => void;
  readonly destroy: () => void;
}

const VALID_RESPONSE_DECISIONS: ReadonlySet<string> = new Set([
  "allow-once",
  "allow-origin",
  "block",
  "dismiss",
]);

interface PendingWaiter {
  settled: boolean;
  readonly settle: (answer: PromptPermissionAnswer) => void;
  readonly cleanup: () => void;
}

interface PendingPermissionEntry {
  readonly requestId: string;
  readonly coalesceKey: string;
  readonly canRememberOrigin: boolean;
  readonly request: BrowserPermissionRequest;
  readonly waiters: Set<PendingWaiter>;
  timer: unknown;
}

const DEFAULT_PERMISSION_TIMEOUT_MS = 60_000;
const DEFAULT_MAX_PENDING_PERMISSIONS = 32;
const DEFAULT_MAX_PENDING_PER_ORIGIN = 8;

function coalesceKeyForPrompt(prompt: PermissionPrompt): string {
  if (prompt.kind === "openExternal") {
    return `openExternal\0${prompt.origin}\0${prompt.externalUrl ?? ""}`;
  }
  if (prompt.kind === "media") {
    const sortedDevices = [...(prompt.mediaDevices ?? [])].sort().join(",");
    return `media\0${prompt.origin}\0${sortedDevices}`;
  }
  return `${prompt.kind}\0${prompt.origin}`;
}

export function createBrowserPermissionDockBridge(
  options: BrowserPermissionDockBridgeOptions = {},
): BrowserPermissionDockBridge {
  const hasDockListener = options.hasDockListener ?? (() => false);
  const onRequest = options.onRequest ?? (() => undefined);
  const onSettled = options.onSettled ?? (() => undefined);
  const timeoutMs = Math.max(1, options.timeoutMs ?? DEFAULT_PERMISSION_TIMEOUT_MS);
  const maxPending = Math.max(1, options.maxPending ?? DEFAULT_MAX_PENDING_PERMISSIONS);
  const maxPendingPerOrigin = Math.max(1, options.maxPendingPerOrigin ?? DEFAULT_MAX_PENDING_PER_ORIGIN);
  const randomId = options.randomId ?? (() => randomUUID());
  const now = options.now ?? (() => Date.now());
  const setTimeoutFn = options.setTimeout ?? ((cb: () => void, ms: number) => setTimeout(cb, ms));
  const clearTimeoutFn =
    options.clearTimeout ?? ((handle: unknown) => clearTimeout(handle as ReturnType<typeof setTimeout>));

  const pendingById = new Map<string, PendingPermissionEntry>();
  const pendingByKey = new Map<string, PendingPermissionEntry>();
  let destroyed = false;

  const removeEntry = (entry: PendingPermissionEntry): boolean => {
    if (!pendingById.has(entry.requestId)) return false;
    pendingById.delete(entry.requestId);
    if (pendingByKey.get(entry.coalesceKey) === entry) {
      pendingByKey.delete(entry.coalesceKey);
    }
    if (entry.timer !== undefined) {
      clearTimeoutFn(entry.timer);
      entry.timer = undefined;
    }
    return true;
  };

  const settleEntry = (
    entry: PendingPermissionEntry,
    answer: PromptPermissionAnswer,
    reason: BrowserPermissionSettledReason,
  ): boolean => {
    if (!removeEntry(entry)) return false;
    const waiters = [...entry.waiters];
    entry.waiters.clear();
    for (const waiter of waiters) {
      waiter.cleanup();
      waiter.settle(answer);
    }
    onSettled({ requestId: entry.requestId, reason });
    return true;
  };

  const attachWaiter = (
    entry: PendingPermissionEntry,
    requester: Electron.WebContents | null,
    origin: string,
    callback: (answer: PromptPermissionAnswer) => void,
  ): void => {
    const waiter: PendingWaiter = {
      settled: false,
      settle: (answer) => {
        if (waiter.settled) return;
        waiter.settled = true;
        callback(answer);
      },
      cleanup: () => undefined,
    };

    const cancelWaiter = () => {
      waiter.cleanup();
      entry.waiters.delete(waiter);
      waiter.settle(undefined);
      if (entry.waiters.size === 0 && pendingById.has(entry.requestId)) {
        removeEntry(entry);
        onSettled({ requestId: entry.requestId, reason: "requester-closed" });
      }
    };

    if (requester !== null) {
      const onDestroyed = () => cancelWaiter();
      const onDidNavigate = (_event: Electron.Event, url: string) => {
        const nextOrigin = permissionOrigin(url);
        if (nextOrigin === null || nextOrigin !== origin) {
          cancelWaiter();
        }
      };
      if (typeof requester.once === "function") {
        requester.once("destroyed", onDestroyed);
      }
      if (typeof requester.on === "function") {
        requester.on("did-navigate", onDidNavigate);
      }
      let cleaned = false;
      (waiter as { cleanup: () => void }).cleanup = () => {
        if (cleaned) return;
        cleaned = true;
        if (typeof requester.removeListener === "function") {
          requester.removeListener("destroyed", onDestroyed);
          requester.removeListener("did-navigate", onDidNavigate);
        }
      };
    }

    entry.waiters.add(waiter);
  };

  const promptPermission: PromptPermission = (requester, prompt, callback) => {
    if (destroyed || !hasDockListener()) {
      callback(undefined);
      return;
    }
    if (requester !== null && typeof requester.isDestroyed === "function" && requester.isDestroyed()) {
      callback(undefined);
      return;
    }

    const coalesceKey = coalesceKeyForPrompt(prompt);
    const existing = pendingByKey.get(coalesceKey);
    if (existing !== undefined) {
      attachWaiter(existing, requester, prompt.origin, callback);
      return;
    }

    if (pendingById.size >= maxPending) {
      callback(undefined);
      return;
    }

    let pendingForOrigin = 0;
    for (const active of pendingById.values()) {
      if (active.request.origin === prompt.origin) pendingForOrigin += 1;
    }
    if (pendingForOrigin >= maxPendingPerOrigin) {
      callback(undefined);
      return;
    }

    const requestId = randomId();
    const choices: ReadonlyArray<BrowserPermissionChoice> = prompt.canRememberOrigin
      ? ["allow-once", "allow-origin", "block"]
      : ["allow-once", "block"];
    const webContentsId =
      requester !== null && typeof requester.id === "number" ? requester.id : null;
    const request: BrowserPermissionRequest = {
      requestId,
      kind: prompt.kind,
      origin: prompt.origin,
      message: prompt.message,
      ...(prompt.detail !== undefined ? { detail: prompt.detail } : {}),
      ...(prompt.mediaDevices !== undefined ? { mediaDevices: [...prompt.mediaDevices] } : {}),
      ...(prompt.externalUrl !== undefined ? { externalUrl: prompt.externalUrl } : {}),
      choices,
      webContentsId,
      createdAt: now(),
    };

    const entry: PendingPermissionEntry = {
      requestId,
      coalesceKey,
      canRememberOrigin: prompt.canRememberOrigin,
      request,
      waiters: new Set(),
      timer: undefined,
    };

    pendingById.set(requestId, entry);
    pendingByKey.set(coalesceKey, entry);
    attachWaiter(entry, requester, prompt.origin, callback);

    entry.timer = setTimeoutFn(() => {
      settleEntry(entry, undefined, "timeout");
    }, timeoutMs);

    onRequest(request);
  };

  const respond = (requestId: string, decision: BrowserPermissionResponseDecision): boolean => {
    const entry = pendingById.get(requestId);
    if (entry === undefined) return false;
    if (!VALID_RESPONSE_DECISIONS.has(decision)) return false;
    const effectiveDecision: BrowserPermissionResponseDecision =
      decision === "allow-origin" && !entry.canRememberOrigin ? "allow-once" : decision;
    const answer: PromptPermissionAnswer =
      effectiveDecision === "dismiss" ? undefined : effectiveDecision;
    return settleEntry(entry, answer, effectiveDecision);
  };

  const listPending = (): ReadonlyArray<BrowserPermissionRequest> =>
    [...pendingById.values()].map((entry) => entry.request);

  const cancelPending = (): void => {
    const entries = [...pendingById.values()];
    for (const entry of entries) {
      settleEntry(entry, undefined, "requester-closed");
    }
  };

  const destroy = (): void => {
    destroyed = true;
    const entries = [...pendingById.values()];
    for (const entry of entries) {
      settleEntry(entry, undefined, "destroyed");
    }
  };

  return {
    promptPermission,
    respond,
    listPending,
    cancelPending,
    destroy,
  };
}

export interface BrowserPermissionsPort {
  readonly platform: NodeJS.Platform;
  readonly promptPermission: PromptPermission;
  /** electron systemPreferences.getMediaAccessStatus. */
  readonly getMediaAccessStatus: (device: MediaDevice) => string;
  /** electron systemPreferences.askForMediaAccess. */
  readonly askForMediaAccess: (device: MediaDevice) => Promise<boolean>;
  /** v1 showed an info box over the guest's window when macOS blocked a device the page was allowed. */
  readonly showMediaBlocked: (requester: Electron.WebContents, message: string, detail: string) => Promise<void>;
  /** Whether an agent, and no person, controls these guest contents now. Without it no agent rule applies. */
  readonly isAgentControlledWebContents?: (webContentsId: number) => boolean;
  /**
   * Whether an agent controls a tab showing this top-level origin (any tab when the origin is unknown). Decides a check
   * that arrives without contents; without it such a check counts as an agent's.
   */
  readonly isAgentControlledOrigin?: (origin: string | null) => boolean;
  readonly log?: (line: string) => void;
}

export interface BrowserPermissionsHandle {
  readonly clearOriginDecisions: (origin?: string) => void;
}

type PermissionSession = Pick<Electron.Session, "setPermissionRequestHandler" | "setPermissionCheckHandler">;

export const installBrowserPermissions = (
  browserSession: PermissionSession,
  port: BrowserPermissionsPort,
): BrowserPermissionsHandle => {
  const { platform, promptPermission } = port;
  let mediaRecoveryOpen = false;

  /** Missing or destroyed contents cannot be shown to be a person's, so they count as agent-controlled. */
  const agentControls = (contents: Electron.WebContents | null): boolean => {
    const isAgentControlled = port.isAgentControlledWebContents;
    if (isAgentControlled === undefined) return false;
    return contents === null || contents.isDestroyed() || isAgentControlled(contents.id);
  };
  const loggedDenials = new Set<string>();
  /** Refused before any prompt or remembered grant, which a person gave for their own tabs. */
  const deniedForAgent = (
    contents: Electron.WebContents | null,
    permission: string,
    rawUrl: string | undefined,
    embeddingOrigin?: string,
  ): boolean => {
    if (!AGENT_DENIED_PERMISSIONS.has(permission)) return false;
    const denied =
      contents === null && embeddingOrigin !== undefined && SUBFRAME_CHECKED_PERMISSIONS.has(permission) && port.isAgentControlledOrigin
        ? port.isAgentControlledOrigin(permissionOrigin(embeddingOrigin))
        : agentControls(contents);
    if (!denied) return false;
    const origin = truncateForPrompt(permissionOrigin(rawUrl) ?? "unknown");
    const line = `browser_permission_denied_agent permission=${permission} origin=${origin}`;
    if (!loggedDenials.has(line) && loggedDenials.size < MAX_LOGGED_AGENT_DENIALS) {
      loggedDenials.add(line);
      port.log?.(line);
    }
    return true;
  };

  /**
   * macOS gates capture devices per app and lists an app under Privacy & Security
   * only after it asks, so ask the OS once the user allowed the page.
   * Returns the devices macOS blocks, so the recovery message names only those; empty means allowed.
   */
  const ensureSystemMediaAccess = async (
    devices: ReadonlyArray<MediaDevice>,
  ): Promise<ReadonlyArray<MediaDevice>> => {
    if (platform !== "darwin") return [];
    const statuses = devices.map((device) => port.getMediaAccessStatus(device));
    const refused = devices.filter(
      (_device, index) => statuses[index] !== "granted" && statuses[index] !== "not-determined",
    );
    if (refused.length > 0) return refused;
    const results = await Promise.all(
      devices.map((device, index) =>
        statuses[index] === "granted" ? true : port.askForMediaAccess(device).catch(() => false),
      ),
    );
    return devices.filter((_device, index) => !results[index]);
  };

  /** Electron launches external protocols after granting openExternal; untrusted pages require confirmation. */
  const confirmOpenExternal = (
    requester: Electron.WebContents | null,
    rawUrl: string | undefined,
    requestingUrl: string | undefined,
    callback: (granted: boolean) => void,
  ): void => {
    const url = externalProtocolPromptUrl(rawUrl);
    if (url === null) {
      callback(false);
      return;
    }
    const protocolName = new URL(url).protocol;
    const origin = permissionOrigin(requestingUrl) ?? protocolName;
    promptPermission(
      requester,
      {
        kind: "openExternal",
        origin,
        canRememberOrigin: false,
        externalUrl: url,
        buttons: [desktopText("trayOpen"), desktopText("cancel")],
        message: desktopText("permissionOpenExternal", { protocol: protocolName.slice(0, -1) }),
        detail: desktopText("permissionExternalDetail", { url: truncateForPrompt(url) }),
      },
      (answer) => {
        const decision = normalizePromptAnswer(answer);
        const granted = decision === "allow-once" || decision === "allow-origin";
        // The agent may have taken the tab while the prompt was open.
        callback(granted && !deniedForAgent(requester, "openExternal", requestingUrl));
      },
    );
  };

  // Location and clipboard decisions are remembered separately for each origin.
  const permissionDecisions = {
    "clipboard-read": new Map<string, boolean>(),
    geolocation: new Map<string, boolean>(),
  };
  const confirmOriginPermission = (
    requester: Electron.WebContents | null,
    permission: keyof typeof permissionDecisions,
    rawUrl: string | undefined,
    callback: (granted: boolean) => void,
  ): void => {
    const origin = permissionOrigin(rawUrl);
    if (origin === null) {
      // A frame URL such as about:srcdoc cannot establish whether its origin is inherited or opaque.
      callback(false);
      return;
    }
    const decisions = permissionDecisions[permission];
    const remembered = decisions.get(origin);
    if (remembered !== undefined) {
      callback(remembered);
      return;
    }
    promptPermission(
      requester,
      {
        kind: permission,
        origin,
        canRememberOrigin: true,
        buttons: [desktopText("allow"), desktopText("block")],
        message:
          permission === "geolocation"
            ? desktopText("permissionLocation", { origin: truncateForPrompt(origin) })
            : desktopText("permissionClipboard", { origin: truncateForPrompt(origin) }),
      },
      (answer) => {
        // The agent may have taken the tab while the prompt was open.
        if (deniedForAgent(requester, permission, rawUrl)) {
          callback(false);
          return;
        }
        const stale = requester?.isDestroyed() === true;
        const decision = normalizePromptAnswer(answer);
        if (decision === "allow-origin") {
          if (!stale) decisions.set(origin, true);
          callback(!stale);
          return;
        }
        if (decision === "allow-once") {
          callback(!stale);
          return;
        }
        if (decision === "block") {
          if (!stale) decisions.set(origin, false);
          callback(false);
          return;
        }
        callback(false);
      },
    );
  };
  // Camera and microphone ask once per origin and device, like clipboard reads.
  const mediaDecisions = new Map<string, boolean>();
  const mediaKey = (origin: string, device: MediaDevice) => `${device} ${origin}`;
  const confirmMedia = (
    requester: Electron.WebContents | null,
    rawUrl: string | undefined,
    mediaTypes: ReadonlyArray<string> | undefined,
    callback: (granted: boolean) => void,
  ): void => {
    const origin = permissionOrigin(rawUrl);
    const devices = [...new Set((mediaTypes ?? []).map(mediaDeviceFor).filter((d) => d !== null))];
    if (origin === null || devices.length === 0) {
      callback(false);
      return;
    }
    const isStale = () => requester?.isDestroyed() === true;
    const refused = () => isStale() || deniedForAgent(requester, "media", rawUrl);
    const finish = (granted: boolean) => {
      if (!granted || refused()) {
        callback(false);
        return;
      }
      void ensureSystemMediaAccess(devices).then(
        (blocked) => {
          const systemGranted = blocked.length === 0;
          if (refused()) {
            callback(false);
            return;
          }
          if (!systemGranted && !mediaRecoveryOpen && requester !== null) {
            mediaRecoveryOpen = true;
            void port
              .showMediaBlocked(requester, mediaBlockedMessage(blocked), desktopText("permissionBlockedDetail"))
              .catch(() => undefined)
              .finally(() => {
                mediaRecoveryOpen = false;
              });
          }
          callback(systemGranted);
        },
        () => callback(false),
      );
    };
    const remembered = devices.map((device) => mediaDecisions.get(mediaKey(origin, device)));
    if (remembered.some((answer) => answer === false)) {
      callback(false);
      return;
    }
    if (remembered.every((answer) => answer === true)) {
      finish(true);
      return;
    }
    const undecided = devices.filter((device) => !mediaDecisions.has(mediaKey(origin, device)));
    promptPermission(
      requester,
      {
        kind: "media",
        origin,
        canRememberOrigin: true,
        mediaDevices: undecided,
        buttons: [desktopText("allow"), desktopText("block")],
        message: mediaRequestMessage(undecided, truncateForPrompt(origin)),
      },
      (answer) => {
        // The agent may have taken the tab while the prompt was open: its answer grants and remembers nothing.
        if (deniedForAgent(requester, "media", rawUrl)) {
          callback(false);
          return;
        }
        const decision = normalizePromptAnswer(answer);
        if (decision === "allow-origin") {
          if (!isStale()) {
            for (const device of undecided) mediaDecisions.set(mediaKey(origin, device), true);
          }
          finish(true);
          return;
        }
        if (decision === "allow-once") {
          finish(true);
          return;
        }
        if (decision === "block") {
          if (!isStale()) {
            for (const device of undecided) mediaDecisions.set(mediaKey(origin, device), false);
          }
          finish(false);
          return;
        }
        finish(false);
      },
    );
  };
  browserSession.setPermissionRequestHandler((webContents, permission, callback, details) => {
    if (deniedForAgent(webContents, permission, "requestingUrl" in details ? details.requestingUrl : undefined)) {
      callback(false);
      return;
    }
    if (permission === "openExternal") {
      if ("isMainFrame" in details && details.isMainFrame === false) {
        callback(false);
        return;
      }
      confirmOpenExternal(
        webContents,
        "externalURL" in details ? details.externalURL : undefined,
        "requestingUrl" in details ? details.requestingUrl : undefined,
        callback,
      );
      return;
    }
    if (permission === "clipboard-read" || permission === "geolocation") {
      confirmOriginPermission(
        webContents,
        permission,
        "requestingUrl" in details ? details.requestingUrl : undefined,
        callback,
      );
      return;
    }
    if (permission === "media") {
      confirmMedia(
        webContents,
        ("securityOrigin" in details ? details.securityOrigin : undefined) ?? details.requestingUrl,
        "mediaTypes" in details ? details.mediaTypes : undefined,
        callback,
      );
      return;
    }
    callback(ALLOWED_PREVIEW_PERMISSIONS.has(permission));
  });
  browserSession.setPermissionCheckHandler((webContents, permission, requestingOrigin, details) => {
    if (deniedForAgent(webContents, permission, requestingOrigin, details?.embeddingOrigin)) return false;
    if (permission === "clipboard-read" || permission === "geolocation") {
      return permissionDecisions[permission].get(permissionOrigin(requestingOrigin) ?? "") === true;
    }
    if (permission === "media") {
      const origin = permissionOrigin(requestingOrigin);
      const device = mediaDeviceFor(details?.mediaType);
      return (
        origin !== null &&
        device !== null &&
        mediaDecisions.get(mediaKey(origin, device)) === true &&
        (platform !== "darwin" || port.getMediaAccessStatus(device) === "granted")
      );
    }
    return ALLOWED_PREVIEW_PERMISSIONS.has(permission);
  });

  const clearOriginDecisions = (origin?: string): void => {
    if (origin === undefined) {
      permissionDecisions["clipboard-read"].clear();
      permissionDecisions.geolocation.clear();
      mediaDecisions.clear();
      return;
    }
    const normalized = permissionOrigin(origin) ?? origin;
    permissionDecisions["clipboard-read"].delete(normalized);
    permissionDecisions.geolocation.delete(normalized);
    mediaDecisions.delete(mediaKey(normalized, "camera"));
    mediaDecisions.delete(mediaKey(normalized, "microphone"));
  };

  return { clearOriginDecisions };
};
