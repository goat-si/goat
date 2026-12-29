// Set crashDumps after userData and start crashReporter before Electron is ready, even for local-only dumps.
import { join } from "node:path";

/** Default Chromium HTTP disk cache cap (256 MiB) applied before app.whenReady(). */
export const DESKTOP_DISK_CACHE_SIZE_BYTES = 256 * 1024 * 1024;

export interface DesktopDiskCacheCommandLine {
  hasSwitch(switchName: string): boolean;
  appendSwitch(switchName: string, value?: string): void;
}

export function applyDesktopDiskCacheCap(commandLine: DesktopDiskCacheCommandLine): void {
  if (!commandLine.hasSwitch("disk-cache-size")) {
    commandLine.appendSwitch("disk-cache-size", String(DESKTOP_DISK_CACHE_SIZE_BYTES));
  }
}

export interface LocalCrashDumpsDeps {
  mkdir(path: string): void;
  setCrashDumpsPath(path: string): void;
  startCrashReporter(options: { readonly uploadToServer: false; readonly compress: true }): void;
}

export function crashDumpsDir(dataDir: string): string {
  return join(dataDir, "crashes");
}

export function startLocalCrashDumps(deps: LocalCrashDumpsDeps, dataDir: string): { readonly dir: string | null; readonly summary: string } {
  const dir = crashDumpsDir(dataDir);
  try {
    deps.mkdir(dir);
    deps.setCrashDumpsPath(dir);
    deps.startCrashReporter({ uploadToServer: false, compress: true });
    return { dir, summary: "crash reports: kept on this machine in " + dir + " (never uploaded)" };
  } catch (error) {
    return { dir: null, summary: "crash reports: not started: " + String(error) };
  }
}
