// Local crash reports (#5631): Electron writes a minidump only once crashReporter.start ran, so a crashed renderer,
// GPU or utility process (and main) left nothing to look at. Dumps go to <data dir>/crashes and stay on this machine
// (uploadToServer false); Help › Show Crash Reports opens that folder. crashDumps is set after userData and before
// start, both before ready (Electron's order).
import { join } from "node:path";

export interface LocalCrashDumpsDeps {
  mkdir(path: string): void;
  setCrashDumpsPath(path: string): void;
  startCrashReporter(options: { readonly uploadToServer: false; readonly compress: true }): void;
}

export function crashDumpsDir(dataDir: string): string {
  return join(dataDir, "crashes");
}

/** Starts local-only crash reports in <data dir>/crashes; a desktop.log line either way. Never throws. */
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
