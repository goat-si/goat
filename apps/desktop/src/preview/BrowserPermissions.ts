// Permission handlers of the one guest session "persist:goat2-browser": GOAT v1 @ 916b5ccc1b2
// apps/desktop/src/preview/BrowserSession.ts:44-83 (ALLOWED_PREVIEW_PERMISSIONS, NEVER_EXTERNAL_PROTOCOLS,
// externalProtocolPromptUrl), :123-138 (truncateForPrompt, permissionOrigin), :376-396 (confirmOpenExternal),
// :657-847 (per-origin decisions, confirmOriginPermission, confirmMedia, setPermissionRequestHandler,
// setPermissionCheckHandler) and BrowserSessionMedia.ts:1-55, adapted to plain TypeScript with an injected port.
// v1's MediaConsent.resets counter (bumped when a profile's cookies are cleared) is left out with clearing
// cookies (slice 2).
// GOAT 2 difference (plan Revision A1 P1-1, A2; docs/parity/goat2-browser-differences.md): v1 asked with a
// dialog (promptPermission :331-375); GOAT 2 asks only through the needs-you dock (structure/70), which does not
// exist yet, so main.ts passes denyUntilDockAsks: every "ask" settles with no answer, which v1 already treats as
// a denial that is not remembered. The fixed allow-list stays as v1.

export type MediaDevice = "camera" | "microphone";

export const mediaDeviceFor = (mediaType: string | undefined): MediaDevice | null =>
  mediaType === "video" ? "camera" : mediaType === "audio" ? "microphone" : null;

export const mediaRequestMessage = (devices: ReadonlyArray<MediaDevice>, origin: string): string =>
  devices.length === 2
    ? `${origin} wants to use your camera and microphone`
    : devices[0] === "microphone"
      ? `${origin} wants to use your microphone`
      : `${origin} wants to use your camera`;

export const mediaBlockedMessage = (devices: ReadonlyArray<MediaDevice>): string =>
  devices.length === 2
    ? "macOS blocked GOAT from using your camera and microphone"
    : devices[0] === "microphone"
      ? "macOS blocked GOAT from using your microphone"
      : "macOS blocked GOAT from using your camera";

export const MEDIA_BLOCKED_DETAIL =
  "Allow GOAT in System Settings › Privacy & Security, then restart GOAT.";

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

const NEVER_EXTERNAL_PROTOCOLS: ReadonlySet<string> = new Set([
  "about:",
  "blob:",
  "chrome:",
  "data:",
  "devtools:",
  "file:",
  "filesystem:",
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
  readonly buttons: readonly [allow: string, deny: string];
  readonly message: string;
  readonly detail?: string;
}

/** v1 promptPermission: settles with `undefined` when the user gave no answer. */
export type PromptPermission = (
  requester: Electron.WebContents | null,
  prompt: PermissionPrompt,
  callback: (answer: boolean | undefined) => void,
) => void;

/** GOAT 2 slice 1: asks go only to the needs-you dock, which does not exist yet; nobody answers. */
export const denyUntilDockAsks: PromptPermission = (_requester, _prompt, callback) => callback(undefined);

export interface BrowserPermissionsPort {
  readonly platform: NodeJS.Platform;
  readonly promptPermission: PromptPermission;
  /** electron systemPreferences.getMediaAccessStatus. */
  readonly getMediaAccessStatus: (device: MediaDevice) => string;
  /** electron systemPreferences.askForMediaAccess. */
  readonly askForMediaAccess: (device: MediaDevice) => Promise<boolean>;
  /** v1 showed an info box over the guest's window when macOS blocked a device the page was allowed. */
  readonly showMediaBlocked: (requester: Electron.WebContents, message: string, detail: string) => Promise<void>;
}

type PermissionSession = Pick<Electron.Session, "setPermissionRequestHandler" | "setPermissionCheckHandler">;

export const installBrowserPermissions = (browserSession: PermissionSession, port: BrowserPermissionsPort): void => {
  const { platform, promptPermission } = port;
  let mediaRecoveryOpen = false;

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
    callback: (granted: boolean) => void,
  ): void => {
    const url = externalProtocolPromptUrl(rawUrl);
    if (url === null) {
      callback(false);
      return;
    }
    promptPermission(
      requester,
      {
        buttons: ["Open", "Cancel"],
        message: `Open this ${new URL(url).protocol.slice(0, -1)} link?`,
        detail: `A page in the browser wants to open another application:\n\n${truncateForPrompt(url)}`,
      },
      (answer) => callback(answer === true),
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
        buttons: ["Allow", "Block"],
        message:
          permission === "geolocation"
            ? `${truncateForPrompt(origin)} wants to know your location`
            : `${truncateForPrompt(origin)} wants to see text and images copied to the clipboard`,
      },
      (answer) => {
        if (answer !== undefined) decisions.set(origin, answer);
        callback(answer === true);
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
    const finish = (granted: boolean) => {
      if (!granted || isStale()) {
        callback(false);
        return;
      }
      void ensureSystemMediaAccess(devices).then(
        (blocked) => {
          const systemGranted = blocked.length === 0;
          if (isStale()) {
            callback(false);
            return;
          }
          if (!systemGranted && !mediaRecoveryOpen && requester !== null) {
            mediaRecoveryOpen = true;
            void port
              .showMediaBlocked(requester, mediaBlockedMessage(blocked), MEDIA_BLOCKED_DETAIL)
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
        buttons: ["Allow", "Block"],
        message: mediaRequestMessage(undecided, truncateForPrompt(origin)),
      },
      (answer) => {
        if (answer !== undefined && !isStale()) {
          for (const device of undecided) mediaDecisions.set(mediaKey(origin, device), answer);
        }
        finish(answer === true);
      },
    );
  };
  browserSession.setPermissionRequestHandler((webContents, permission, callback, details) => {
    if (permission === "openExternal") {
      confirmOpenExternal(
        webContents,
        "externalURL" in details ? details.externalURL : undefined,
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
  browserSession.setPermissionCheckHandler((_webContents, permission, requestingOrigin, details) => {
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
};
