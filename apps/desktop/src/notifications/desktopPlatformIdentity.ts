import type { DesktopBuildChannel, DesktopChannelIdentity } from "../app/desktopChannel.ts";

export function desktopAppUserModelId(identity: DesktopChannelIdentity): string {
  return identity.bundleId;
}

// Keep these CLSIDs stable across updates. Electron otherwise leaves new registry keys when
// setup rewrites the shortcut. Installed shortcuts and the uninstaller also reference these IDs.
const TOAST_ACTIVATOR_CLSIDS: Readonly<Record<DesktopBuildChannel, string>> = {
  stable: "{1C39C503-5DCF-432B-96FA-E30814A4D861}",
  nightly: "{267201C2-172D-4AF8-93B2-BE1EFF2102E9}",
  dev: "{A19FE6DB-8A56-47D3-8E28-2464581727A2}",
};

export function desktopToastActivatorClsid(identity: DesktopChannelIdentity): string {
  return TOAST_ACTIVATOR_CLSIDS[identity.channel];
}

// Set the process identity before app.whenReady().
export function applyWindowsAppUserModelId(deps: {
  readonly platform: NodeJS.Platform;
  readonly identity: DesktopChannelIdentity;
  readonly setAppUserModelId: (id: string) => void;
  readonly setToastActivatorCLSID: (id: string) => void;
}): string | null {
  if (deps.platform !== "win32") return null;
  const aumid = desktopAppUserModelId(deps.identity);
  deps.setAppUserModelId(aumid);
  deps.setToastActivatorCLSID(desktopToastActivatorClsid(deps.identity));
  return aumid;
}

// Constructing a Linux tray without a display can crash startup.
export function canInstallDesktopTray(
  platform: NodeJS.Platform,
  env: Readonly<Record<string, string | undefined>>,
): boolean {
  if (platform !== "linux") return true;
  return Boolean(env.DISPLAY?.trim() || env.WAYLAND_DISPLAY?.trim());
}

export function safeInstallDesktopTray<T>(
  platform: NodeJS.Platform,
  env: Readonly<Record<string, string | undefined>>,
  install: () => T,
  log?: (message: string) => void,
): T | null {
  if (!canInstallDesktopTray(platform, env)) {
    log?.("desktop tray skipped: headless Linux session (no DISPLAY or WAYLAND_DISPLAY)");
    return null;
  }
  try {
    return install();
  } catch (error) {
    log?.(`desktop tray unavailable: ${String(error)}`);
    return null;
  }
}
