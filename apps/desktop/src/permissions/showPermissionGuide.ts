// Adapted from GOAT 1 apps/desktop/src/permissions/MacPermissions.ts:24-50 @ 916b5ccc1b2.
import * as Electron from "electron";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { MacPermissionHelper } from "./MacPermissionHelper.ts";
import { createGuideController } from "./guideController.ts";
import { systemSettingsUrl } from "./systemSettings.ts";
export { isTrustedGuideTarget, ownGuideBundle } from "./guideController.ts";

const here = dirname(fileURLToPath(import.meta.url));
const controller = createGuideController({
  helper: new MacPermissionHelper(Electron), platform: process.platform, packaged: Electron.app.isPackaged,
  executable: process.execPath, preload: join(here, "..", "mac-permission-preload.cjs"),
  icons: [join(here, "..", "..", "icon.png")], granted: (permission) => permission === "accessibility" ? Electron.systemPreferences.isTrustedAccessibilityClient(false) : Electron.systemPreferences.getMediaAccessStatus("screen") === "granted",
  openSettings: (permission) => Electron.shell.openExternal(systemSettingsUrl(permission)!),
});
export const { showPermissionGuide, closePermissionGuide } = controller;
