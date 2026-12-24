import type { DesktopBuildChannel, DesktopChannelIdentity } from "../app/desktopChannel.ts";

/** Channel-scoped Windows AppUserModelID (distinct for Stable, Nightly, and Dev). */
export function desktopAppUserModelId(identity: DesktopChannelIdentity): string {
  return identity.bundleId;
}

/**
 * The COM class Windows starts when a notification is clicked. Fixed per channel: without one Electron makes up a new
 * CLSID whenever the installer has rewritten the shortcut, leaving one more registry key behind after every update.
 * Never change these: installed shortcuts and the uninstaller (scripts/release/windows-nsis-script.ts) name them.
 */
const TOAST_ACTIVATOR_CLSIDS: Readonly<Record<DesktopBuildChannel, string>> = {
  stable: "{1C39C503-5DCF-432B-96FA-E30814A4D861}",
  nightly: "{267201C2-172D-4AF8-93B2-BE1EFF2102E9}",
  dev: "{A19FE6DB-8A56-47D3-8E28-2464581727A2}",
};

export function desktopToastActivatorClsid(identity: DesktopChannelIdentity): string {
  return TOAST_ACTIVATOR_CLSIDS[identity.channel];
}

/**
 * Sets Electron's process-wide Windows AppUserModelID and toast activator CLSID before `app.whenReady()`.
 * Safe no-op on non-Windows platforms.
 */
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

/**
 * On Linux, constructing an Electron `Tray` without a graphical display (`DISPLAY` or
 * `WAYLAND_DISPLAY`) can fail or crash startup on headless environments.
 */
export function canInstallDesktopTray(
  platform: NodeJS.Platform,
  env: Readonly<Record<string, string | undefined>>,
): boolean {
  if (platform !== "linux") return true;
  return Boolean(env.DISPLAY?.trim() || env.WAYLAND_DISPLAY?.trim());
}

/** Installs the system tray only when supported and catches platform tray errors safely. */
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
