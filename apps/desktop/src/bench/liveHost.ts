// Bench mode refuses a data folder a running host serves (bench/desktopBench.ts): it is someone's live GOAT, not a
// harness scratch folder. Electron-free and tiny: bench/mainBench.ts reads it synchronously at main.ts's start, before
// this app has started a host of its own.
import { readFileSync } from "node:fs";
import { join } from "node:path";

/** host.json's pid when that process is alive (signal 0: it exists, or exists but is not ours), else null. */
export function liveHostPidOf(dataDir: string): number | null {
  let pid: unknown;
  try {
    pid = (JSON.parse(readFileSync(join(dataDir, "host.json"), "utf8")) as { pid?: unknown }).pid;
  } catch {
    return null;
  }
  if (typeof pid !== "number" || !Number.isInteger(pid) || pid <= 0) return null;
  try {
    process.kill(pid, 0);
    return pid;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM" ? pid : null;
  }
}

