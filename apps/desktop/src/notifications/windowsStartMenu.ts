import { existsSync, readdirSync, unlinkSync } from "node:fs";
import { join, win32 } from "node:path";
import type { DesktopChannelIdentity } from "../app/desktopChannel.ts";
import { desktopAppUserModelId, desktopToastActivatorClsid } from "./desktopPlatformIdentity.ts";

function startMenuPrograms(appDataDir: string | undefined): string | null {
  const base = appDataDir?.trim();
  return base ? join(base, "Microsoft", "Windows", "Start Menu", "Programs") : null;
}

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
  readonly cwd?: string;
  readonly icon?: string;
  readonly iconIndex?: number;
}

// Match the process identity and toast activator so Electron leaves the installer's shortcut intact.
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

// Older builds created Electron.lnk. Both target and channel ID must match to exclude other Electron apps.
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

const UPDATE_FOLDER_SUFFIXES = [".update-old", ".update-new"] as const;

export interface ShortcutRepairOptions {
  readonly target: string;
  readonly cwd?: string;
  readonly icon?: string;
  readonly iconIndex?: number;
}

/** Where a person's shortcuts to the app live. Windows keeps pins as .lnk files under Quick Launch. */
export function windowsShortcutFolders(appDataDir: string | undefined, desktopDir: string | undefined): readonly string[] {
  const programs = startMenuPrograms(appDataDir);
  if (programs === null) return desktopDir ? [desktopDir] : [];
  const pinned = join(appDataDir as string, "Microsoft", "Internet Explorer", "Quick Launch", "User Pinned");
  return [programs, join(pinned, "TaskBar"), join(pinned, "StartMenu"), ...(desktopDir ? [desktopDir] : [])];
}

// A pin resolved during an update can point into a temporary install directory.
// Only repair an exact match for this executable there and preserve the user's other properties.
export function repairUpdateFolderShortcuts(deps: {
  readonly platform: NodeJS.Platform;
  readonly isPackaged: boolean;
  readonly execPath: string;
  readonly folders: readonly string[];
  readonly listFolder: (path: string) => readonly string[];
  readonly readShortcutLink: (path: string) => ShortcutDetailsLike;
  readonly writeShortcutLink: (path: string, operation: "update", options: ShortcutRepairOptions) => boolean;
  readonly log?: (message: string) => void;
}): number {
  if (deps.platform !== "win32" || !deps.isPackaged) return 0;
  const installDir = win32.dirname(deps.execPath);
  // Running from such a folder itself (exit 7): its shortcuts are right until setup moves it back.
  if (UPDATE_FOLDER_SUFFIXES.some((suffix) => installDir.toLowerCase().endsWith(suffix))) return 0;
  const stale = UPDATE_FOLDER_SUFFIXES.map((suffix) => installDir + suffix);
  const exe = win32.basename(deps.execPath);
  const moved = (path: string | undefined): string | undefined => {
    const own = path?.trim() ?? "";
    // Compared piece by piece at the folder's own length: some letters change length in lower case.
    const folder = stale.find((dir) => normalizeWindowsPath(own.slice(0, dir.length)) === normalizeWindowsPath(dir) && /^(?:[\\/]|$)/u.test(own.slice(dir.length)));
    return folder === undefined ? undefined : installDir + own.slice(folder.length);
  };
  let repaired = 0;
  for (const folder of deps.folders) {
    let names: readonly string[];
    try {
      names = deps.listFolder(folder);
    } catch {
      continue; // No such folder: nothing was pinned.
    }
    for (const name of names) {
      if (!name.toLowerCase().endsWith(".lnk")) continue;
      const path = join(folder, name);
      try {
        const link = deps.readShortcutLink(path);
        if (link.target === undefined || !stale.some((dir) => normalizeWindowsPath(link.target as string) === normalizeWindowsPath(dir + "\\" + exe))) continue;
        const cwd = moved(link.cwd);
        const icon = moved(link.icon);
        const written = deps.writeShortcutLink(path, "update", {
          target: deps.execPath,
          ...(cwd !== undefined ? { cwd } : {}),
          // Electron sets the icon only together with its index.
          ...(icon !== undefined ? { icon, iconIndex: link.iconIndex ?? 0 } : {}),
        });
        if (written) repaired++;
        else deps.log?.("could not repair the shortcut " + name);
      } catch (error) {
        deps.log?.("shortcut " + name + " skipped: " + String(error));
      }
    }
  }
  if (repaired > 0) deps.log?.("repaired " + String(repaired) + " shortcut(s) that named an update folder");
  return repaired;
}

interface StartMenuElectron {
  readonly app: { readonly isPackaged: boolean; getPath(name: "desktop"): string; once(event: "will-quit", listener: () => void): unknown };
  readonly shell: {
    readShortcutLink(path: string): ShortcutDetailsLike;
    writeShortcutLink(path: string, operation: "update", options: ShortcutRepairOptions & ShortcutDetailsLike): boolean;
  };
}

function desktopFolder(app: StartMenuElectron["app"]): string | undefined {
  try {
    return app.getPath("desktop");
  } catch {
    return undefined;
  }
}

export function maintainWindowsStartMenu(
  { app, shell }: StartMenuElectron,
  identity: DesktopChannelIdentity,
  log: (message: string) => void,
  host = { platform: process.platform, execPath: process.execPath, appDataDir: process.env.APPDATA, existsSync, listFolder: (path: string): readonly string[] => readdirSync(path), removeFile: unlinkSync as (path: string) => void },
): void {
  const deps = { ...host, identity, log, readShortcutLink: (path: string) => shell.readShortcutLink(path) };
  if (host.platform === "win32") {
    repairUpdateFolderShortcuts({
      ...deps,
      isPackaged: app.isPackaged,
      folders: windowsShortcutFolders(host.appDataDir, desktopFolder(app)),
      writeShortcutLink: (path, operation, options) => shell.writeShortcutLink(path, operation, options),
    });
  }
  syncWindowsStartMenuShortcutAumid({
    ...deps,
    isPackaged: app.isPackaged,
    writeShortcutLink: (path, operation, options) => shell.writeShortcutLink(path, operation, options),
  });
  removeStaleElectronShortcut(deps);
  // An unpackaged run is the stock electron.exe, whose ProductName is "Electron": take its shortcut away again on quit.
  if (!app.isPackaged) app.once("will-quit", () => removeStaleElectronShortcut(deps));
}
