import { DESKTOP_TEXT_EN } from "../i18n/desktopText.ts";
// Adapted from apps/desktop/src/updates/updateInstallation.ts:5-35 @ 916b5ccc1b2.
export type DesktopUpdateInstallationReason = "translocated" | "read-only-volume" | "needs-admin" | "windows-custom-folder";

export function classifyDesktopUpdateInstallation(input: {
  readonly platform: string;
  readonly appBundlePath: string;
  readonly bundleWritable: boolean;
  readonly parentWritable: boolean;
  readonly readOnlyVolume: boolean;
  /** Windows: whether GOAT runs from the folder its installer can update (windowsUpdateInstaller.ts). */
  readonly windowsDefaultFolder?: boolean;
}): DesktopUpdateInstallationReason | null {
  // #4764: say so before a ~300 MB download that could only fail at install time.
  if (input.platform === "win32") return input.windowsDefaultFolder === false ? "windows-custom-folder" : null;
  if (input.platform !== "darwin") return null;
  if (input.appBundlePath.includes("/AppTranslocation/")) return "translocated";
  if (input.readOnlyVolume) return "read-only-volume";
  if (!input.bundleWritable || !input.parentWritable) return "needs-admin";
  return null;
}

export function getDesktopUpdateInstallationMessage(
  reason: DesktopUpdateInstallationReason,
): string {
  switch (reason) {
    case "translocated": return DESKTOP_TEXT_EN.updateInstallTranslocated;
    case "read-only-volume": return DESKTOP_TEXT_EN.updateInstallReadOnly;
    case "needs-admin": return DESKTOP_TEXT_EN.updateInstallNeedsAdmin;
    case "windows-custom-folder": return DESKTOP_TEXT_EN.updateInstallWindowsCustomFolder;
  }
}
