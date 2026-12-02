// Desktop entrypoint wiring MacPermissionHelper to Electron for macOS TCC permission setup.
import * as Electron from "electron";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createDefaultGrantReadLogger, MacPermissionHelper } from "./MacPermissionHelper.ts";
import { createGuideController } from "./guideController.ts";
import { probeMacHelperGrant } from "./probeHelperGrant.ts";
export {
  isTrustedGuideTarget,
  ownGuideBundle,
  resolveDefaultHelperGuideTarget,
  resolveLocalGuideTarget,
  resolveTrustedGuideTarget,
} from "./guideController.ts";

const here = dirname(fileURLToPath(import.meta.url));
const controller = createGuideController({
  helper: new MacPermissionHelper(
    Electron,
    undefined,
    undefined,
    createDefaultGrantReadLogger(),
  ),
  platform: process.platform,
  packaged: Electron.app.isPackaged,
  executable: process.execPath,
  preload: join(here, "..", "mac-permission-preload.cjs"),
  icons: [join(here, "..", "..", "icon.png")],
  granted: (permission) =>
    permission === "accessibility"
      ? Electron.systemPreferences.isTrustedAccessibilityClient(false)
      : Electron.systemPreferences.getMediaAccessStatus("screen") === "granted",
  grantedTarget: (permission, bundlePath) => probeMacHelperGrant(bundlePath, permission),
});
export const { showPermissionGuide, closePermissionGuide, closeLocalPermissionGuide } = controller;
