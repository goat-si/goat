// Upkeep of this app's Windows Start Menu shortcuts. Loaded with import() after startup (mainReady.ts): nothing here is
// needed before the first window, so it stays out of the boot chunk (bootBundle.test.ts).
import { existsSync, unlinkSync } from "node:fs";
import { join } from "node:path";
import type { DesktopChannelIdentity } from "../app/desktopChannel.ts";
import { desktopAppUserModelId, desktopToastActivatorClsid } from "./desktopPlatformIdentity.ts";

function startMenuPrograms(appDataDir: string | undefined): string | null {
  const base = appDataDir?.trim();
  return base ? join(base, "Microsoft", "Windows", "Start Menu", "Programs") : null;
}

/**
 * Start Menu shortcut written by the Windows NSIS installer (`$SMPROGRAMS\<displayName>.lnk`).
 * Returns null when APPDATA is unavailable.
 */
export function windowsStartMenuShortcutPath(
  identity: DesktopChannelIdentity,
  appDataDir: string | undefined,
): string | null {
  const programs = startMenuPrograms(appDataDir);
  return programs === null ? null : join(programs, `${identity.displayName}.lnk`);
}

function normalizeWindowsPath(path: string): string {
  return path.replaceAll("/", "\\").trim().toLowerCase();
}

export interface ShortcutDetailsLike {
  readonly target?: string;
  readonly appUserModelId?: string;
  readonly toastActivatorClsid?: string;
}

/**
 * Stamps `PKEY_AppUserModel_ID` and the toast activator CLSID onto the existing Start Menu `.lnk` created by the installer using
 * Electron's native `shell.readShortcutLink` / `shell.writeShortcutLink(..., "update", ...)` so
 * Windows Action Center toasts and taskbar pins resolve to the same channel AUMID as the process.
 * With both set, Electron finds the shortcut valid and leaves it as the installer wrote it.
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
    options: { readonly target: string; readonly appUserModelId: string; readonly toastActivatorClsid: string },
  ) => boolean;
  readonly log?: (message: string) => void;
}): boolean {
  if (deps.platform !== "win32" || !deps.isPackaged) return false;
  const shortcutPath = windowsStartMenuShortcutPath(deps.identity, deps.appDataDir);
  if (!shortcutPath || !deps.existsSync(shortcutPath)) return false;
  const aumid = desktopAppUserModelId(deps.identity);
  const toastActivatorClsid = desktopToastActivatorClsid(deps.identity);
  try {
    const existing = deps.readShortcutLink(shortcutPath);
    if (!existing.target || normalizeWindowsPath(existing.target) !== normalizeWindowsPath(deps.execPath)) {
      return false;
    }
    if (existing.appUserModelId === aumid && existing.toastActivatorClsid?.toUpperCase() === toastActivatorClsid) return false;
    return deps.writeShortcutLink(shortcutPath, "update", {
      target: deps.execPath,
      appUserModelId: aumid,
      toastActivatorClsid,
    });
  } catch (error) {
    deps.log?.(`windows start menu shortcut AUMID sync skipped: ${String(error)}`);
    return false;
  }
}

/**
 * #7235: builds whose exe still said ProductName "Electron" made Electron write an Electron.lnk for this app. Removes it
 * only when the link itself proves it is ours: its target is this exe and its AppUserModelID is this channel's. Any
 * other Electron app's shortcut, or one that cannot be read, stays.
 */
export function removeStaleElectronShortcut(deps: {
  readonly platform: NodeJS.Platform;
  readonly identity: DesktopChannelIdentity;
  readonly execPath: string;
  readonly appDataDir: string | undefined;
  readonly existsSync: (path: string) => boolean;
  readonly readShortcutLink: (path: string) => ShortcutDetailsLike;
  readonly removeFile: (path: string) => void;
  readonly log?: (message: string) => void;
}): boolean {
  if (deps.platform !== "win32") return false;
  const programs = startMenuPrograms(deps.appDataDir);
  if (programs === null) return false;
  const shortcutPath = join(programs, "Electron.lnk");
  if (!deps.existsSync(shortcutPath)) return false;
  try {
    const link = deps.readShortcutLink(shortcutPath);
    if (!link.target || normalizeWindowsPath(link.target) !== normalizeWindowsPath(deps.execPath)) return false;
    if (link.appUserModelId !== desktopAppUserModelId(deps.identity)) return false;
    deps.removeFile(shortcutPath);
    deps.log?.("removed this app's leftover Electron.lnk from the Start Menu");
    return true;
  } catch (error) {
    deps.log?.(`leftover Electron.lnk cleanup skipped: ${String(error)}`);
    return false;
  }
}

interface StartMenuElectron {
  readonly app: { readonly isPackaged: boolean; once(event: "will-quit", listener: () => void): unknown };
  readonly shell: {
    readShortcutLink(path: string): ShortcutDetailsLike;
    writeShortcutLink: Parameters<typeof syncWindowsStartMenuShortcutAumid>[0]["writeShortcutLink"];
  };
}

/** Startup upkeep: the installer's shortcut carries this app's identity, and no Electron.lnk of ours is left. */
export function maintainWindowsStartMenu(
  { app, shell }: StartMenuElectron,
  identity: DesktopChannelIdentity,
  log: (message: string) => void,
  host = { platform: process.platform, execPath: process.execPath, appDataDir: process.env.APPDATA, existsSync, removeFile: unlinkSync as (path: string) => void },
): void {
  const deps = { ...host, identity, log, readShortcutLink: (path: string) => shell.readShortcutLink(path) };
  syncWindowsStartMenuShortcutAumid({
    ...deps,
    isPackaged: app.isPackaged,
    writeShortcutLink: (path, operation, options) => shell.writeShortcutLink(path, operation, options),
  });
  removeStaleElectronShortcut(deps);
  // An unpackaged run is the stock electron.exe, whose ProductName is "Electron": take its shortcut away again on quit.
  if (!app.isPackaged) app.once("will-quit", () => removeStaleElectronShortcut(deps));
}
