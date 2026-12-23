// GOAT's own windows never open the camera. The app holds macOS camera access so its host can show an iPhone or iPad
// connected by USB (scripts/build-dev-app.sh NSCameraUsageDescription); a page in the app window must not use that
// grant. Everything else answers as Electron does without a handler. Pages in the in-app browser have their own
// session and per-site questions (preview/BrowserPermissions.ts).
import type { Session } from "electron";

type PermissionSession = Pick<Session, "setPermissionRequestHandler" | "setPermissionCheckHandler">;

export function denyCameraInAppWindows(session: PermissionSession): void {
  session.setPermissionRequestHandler((_contents, permission, callback, details) => {
    // A tab recording (getDisplayMedia) lists no media type, and voice input lists only audio.
    const wantsCamera = permission === "media" && "mediaTypes" in details && details.mediaTypes?.includes("video") === true;
    callback(!wantsCamera);
  });
  session.setPermissionCheckHandler((_contents, permission, _origin, details) => {
    // Electron's own answer without a handler: every permission but this one.
    if (permission === "deprecated-sync-clipboard-read") return false;
    return !(permission === "media" && details.mediaType === "video");
  });
}
