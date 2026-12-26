// Explicit allowlist permission policy for GOAT app windows (session.defaultSession).
// Kept in the lazy mainSubsystems chunk and registered by mainSubsystemInstall.ts with main.ts's exact isAppUrl
// before main.ts calls denyCameraInAppWindows(session.defaultSession).
import type { PermissionSession } from "./appWindowPermissions.ts";

const CONTROL_OR_WHITESPACE = /[\s\u0000-\u001f\u007f]/;

/**
 * Web permissions legitimately used by GOAT's own trusted top-level app frame.
 * Every other permission (camera, geolocation, midi, openExternal, pointerLock, hid, serial, usb, bluetooth,
 * fileSystem, deprecated-sync-clipboard-read, etc.) and every subframe request is denied.
 */
export const ALLOWED_APP_PERMISSIONS: ReadonlySet<string> = new Set([
  "display-capture",
  "clipboard-read",
  "clipboard-sanitized-write",
  "fullscreen",
  "local-fonts",
  "loopback-network",
  "notifications",
]);

function isTrustedAppUrl(url: string | undefined, isAppUrl: (url: string | undefined) => boolean): boolean {
  if (typeof url !== "string" || url.length === 0 || CONTROL_OR_WHITESPACE.test(url)) return false;
  try {
    const parsed = new URL(url);
    if (parsed.username.length > 0 || parsed.password.length > 0) return false;
  } catch {
    return false;
  }
  return isAppUrl(url) === true;
}

export function installAppWindowPermissions(
  session: PermissionSession,
  options: { readonly isAppUrl: (url: string | undefined) => boolean },
): void {
  const { isAppUrl } = options;

  session.setPermissionRequestHandler((contents, permission, callback, details) => {
    if (details?.isMainFrame !== true) {
      callback(false);
      return;
    }
    const contentsUrl = typeof contents?.getURL === "function" ? contents.getURL() : "";
    if (!isTrustedAppUrl(contentsUrl, isAppUrl) || !isTrustedAppUrl(details.requestingUrl, isAppUrl)) {
      callback(false);
      return;
    }
    if ("securityOrigin" in details && details.securityOrigin !== undefined && !isTrustedAppUrl(details.securityOrigin, isAppUrl)) {
      callback(false);
      return;
    }
    if (permission === "media") {
      // Voice input requests ["audio"]; tab recording (getDisplayMedia) passes []. Camera ("video") is always denied.
      const mediaTypes = "mediaTypes" in details ? details.mediaTypes : undefined;
      const allowedMedia =
        Array.isArray(mediaTypes) &&
        !mediaTypes.includes("video") &&
        mediaTypes.every((mediaType) => mediaType === "audio");
      callback(allowedMedia);
      return;
    }
    callback(ALLOWED_APP_PERMISSIONS.has(permission));
  });

  session.setPermissionCheckHandler((contents, permission, requestingOrigin, details) => {
    if (details?.isMainFrame !== true) return false;
    // Electron 45 populates embeddingOrigin with the top-level origin even on main-frame checks; require any
    // non-empty embeddingOrigin to match a trusted app URL (subframes are already blocked by isMainFrame !== true).
    if (
      typeof details?.embeddingOrigin === "string" &&
      details.embeddingOrigin.length > 0 &&
      !isTrustedAppUrl(details.embeddingOrigin, isAppUrl)
    ) {
      return false;
    }
    if (!isTrustedAppUrl(requestingOrigin, isAppUrl)) return false;
    if (contents !== null) {
      const contentsUrl = typeof contents?.getURL === "function" ? contents.getURL() : "";
      if (!isTrustedAppUrl(contentsUrl, isAppUrl)) return false;
    }
    if (details.requestingUrl !== undefined && !isTrustedAppUrl(details.requestingUrl, isAppUrl)) return false;
    if (details.securityOrigin !== undefined && !isTrustedAppUrl(details.securityOrigin, isAppUrl)) return false;
    if (permission === "media") return details.mediaType === "audio";
    return ALLOWED_APP_PERMISSIONS.has(permission);
  });

  // Block USB, HID, and serial hardware device permissions in app windows.
  session.setDevicePermissionHandler(() => false);
  if (typeof session.on === "function") {
    const on = session.on.bind(session) as (event: string, listener: (...args: unknown[]) => void) => void;
    on("select-hid-device", (event, _details, callback) => {
      (event as { preventDefault(): void }).preventDefault();
      (callback as () => void)();
    });
    on("select-usb-device", (event, _details, callback) => {
      (event as { preventDefault(): void }).preventDefault();
      (callback as () => void)();
    });
    on("select-serial-port", (event, _ports, _contents, callback) => {
      (event as { preventDefault(): void }).preventDefault();
      (callback as (portId: string) => void)("");
    });
  }
}
