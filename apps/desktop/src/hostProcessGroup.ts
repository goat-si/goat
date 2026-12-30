import { execFileSync } from "node:child_process";

export const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

// On Windows only the root PID can be probed. A POSIX group can outlive its leader.
export function groupAlive(pgid: number, platform: NodeJS.Platform = process.platform): boolean {
  try {
    process.kill(platform === "win32" ? pgid : -pgid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

export function signalGroup(pgid: number, signal: NodeJS.Signals, platform: NodeJS.Platform = process.platform): void {
  if (platform === "win32") {
    // Node cannot signal a tree on Windows: taskkill ends the host and the agents it started.
    const args = ["/PID", String(pgid), "/T", ...(signal === "SIGKILL" ? ["/F"] : [])];
    try {
      execFileSync("taskkill", args, { stdio: "ignore", timeout: 10_000, windowsHide: true });
    } catch {
      // Already gone, or refused: the caller checks groupAlive.
    }
    return;
  }
  try {
    process.kill(-pgid, signal);
  } catch {
    // Group already empty.
  }
}

export interface ProcessTreeOps {
  readonly platform: NodeJS.Platform;
  readonly alive: (pgid: number) => boolean;
  readonly signal: (pgid: number, signal: NodeJS.Signals) => void;
}

export interface KillGroupOptions {
  readonly ops?: ProcessTreeOps;
  // Windows may reuse the PID after Node reports exit. Never target the tree after that point.
  readonly leaderExited?: () => boolean;
}

const platformTreeOps = (): ProcessTreeOps => ({
  platform: process.platform,
  alive: (pgid) => groupAlive(pgid),
  signal: (pgid, signal) => signalGroup(pgid, signal),
});

async function waitUntil(check: () => boolean, timeoutMs: number, stepMs = 25): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (check()) return true;
    await sleep(stepMs);
  }
  return check();
}

// Run taskkill synchronously after the check so Node cannot deliver exit and release the PID in between.
// The tree walk follows parent PIDs, which can include stale references to a reused PID.
export async function killGroup(pgid: number, graceMs: number, killWaitMs = 2_000, options: KillGroupOptions = {}): Promise<boolean> {
  const ops = options.ops ?? platformTreeOps();
  const ours = () => ops.platform !== "win32" || options.leaderExited?.() !== true;
  const alive = () => ours() && ops.alive(pgid);
  if (!alive()) return true;
  ops.signal(pgid, "SIGTERM");
  if (await waitUntil(() => !alive(), graceMs)) return true;
  // Checked again right before the signal: the leader may have exited during the grace wait.
  if (!alive()) return true;
  ops.signal(pgid, "SIGKILL");
  return waitUntil(() => !alive(), killWaitMs);
}

export const endRecordedEngineGroups = async (...args: Parameters<typeof import("./hostEngineGroups.ts").endRecordedEngineGroups>): Promise<number[]> =>
  (await import("./hostEngineGroups.ts")).endRecordedEngineGroups(...args);
