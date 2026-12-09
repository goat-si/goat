import { join } from "node:path";
import type { DesktopChannelIdentity } from "../app/desktopChannel.ts";

/** Channel-scoped Windows AppUserModelID (distinct for Stable, Nightly, and Dev). */
export function desktopAppUserModelId(identity: DesktopChannelIdentity): string {
  return identity.bundleId;
}

/**
 * Start Menu shortcut written by the Windows NSIS installer (`$SMPROGRAMS\<displayName>.lnk`).
 * Returns null when APPDATA is unavailable.
 */
export function windowsStartMenuShortcutPath(
  identity: DesktopChannelIdentity,
  appDataDir: string | undefined,
): string | null {
  const base = appDataDir?.trim();
  if (!base) return null;
  return join(base, "Microsoft", "Windows", "Start Menu", "Programs", `${identity.displayName}.lnk`);
}

function normalizeWindowsPath(path: string): string {
  return path.replaceAll("/", "\\").trim().toLowerCase();
}

/**
 * Sets Electron's process-wide Windows AppUserModelID before `app.whenReady()`.
 * Safe no-op on non-Windows platforms.
 */
export function applyWindowsAppUserModelId(deps: {
  readonly platform: NodeJS.Platform;
  readonly identity: DesktopChannelIdentity;
  readonly setAppUserModelId: (id: string) => void;
}): string | null {
  if (deps.platform !== "win32") return null;
  const aumid = desktopAppUserModelId(deps.identity);
  deps.setAppUserModelId(aumid);
  return aumid;
}

export interface ShortcutDetailsLike {
  readonly target?: string;
  readonly appUserModelId?: string;
}

/**
 * Stamps `PKEY_AppUserModel_ID` onto the existing Start Menu `.lnk` created by the installer using
 * Electron's native `shell.readShortcutLink` / `shell.writeShortcutLink(..., "update", ...)` so
 * Windows Action Center toasts and taskbar pins resolve to the same channel AUMID as the process.
 */
export function syncWindowsStartMenuShortcutAumid(deps: {
  readonly platform: NodeJS.Platform;
  readonly isPackaged: boolean;
  readonly identity: DesktopChannelIdentity;
  readonly execPath: string;
  readonly appDataDir: string | undefined;
  readonly existsSync: (path: string) => boolean;
  readonly readShortcutLink: (path: string) => ShortcutDetailsLike;
  readonly writeShortcutLink: (
    path: string,
    operation: "update",
    options: { readonly target: string; readonly appUserModelId: string },
  ) => boolean;
  readonly log?: (message: string) => void;
}): boolean {
  if (deps.platform !== "win32" || !deps.isPackaged) return false;
  const shortcutPath = windowsStartMenuShortcutPath(deps.identity, deps.appDataDir);
  if (!shortcutPath || !deps.existsSync(shortcutPath)) return false;
  const aumid = desktopAppUserModelId(deps.identity);
  try {
    const existing = deps.readShortcutLink(shortcutPath);
    if (!existing.target || normalizeWindowsPath(existing.target) !== normalizeWindowsPath(deps.execPath)) {
      return false;
    }
    if (existing.appUserModelId === aumid) return false;
    return deps.writeShortcutLink(shortcutPath, "update", {
      target: deps.execPath,
      appUserModelId: aumid,
    });
  } catch (error) {
    deps.log?.(`windows start menu shortcut AUMID sync skipped: ${String(error)}`);
    return false;
  }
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
