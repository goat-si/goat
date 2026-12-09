// Process-group helpers for the host supervisor: probe, signal and kill the group (POSIX) or process tree (Windows)
// a spawned host owns (split out of ./hostSupervisor.ts, which re-exports the public names). No Electron imports.
import { execFileSync } from "node:child_process";

export const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/**
 * True while any process is still in the group (ESRCH = empty). Windows has no process groups:
 * there the "group" is the host's pid and its process tree (taskkill /T), and alive means the pid.
 */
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

/** How killGroup reaches processes; tests pass another platform's (Windows: pid + taskkill /T). */
export interface ProcessTreeOps {
  readonly platform: NodeJS.Platform;
  readonly alive: (pgid: number) => boolean;
  readonly signal: (pgid: number, signal: NodeJS.Signals) => void;
}

export interface KillGroupOptions {
  readonly ops?: ProcessTreeOps;
  /**
   * Whether the group's leader (the host this app spawned) has been seen to exit. On Windows the
   * tree is reached by the leader's pid; once Node reported its exit that pid is no longer held
   * and may already name an unrelated process (corpus windows-fast-pid-reuse), so the tree then
   * counts as gone and nothing is signalled. Ignored on POSIX: the group outlives its leader while
   * agents remain in it, and the signal goes to the group.
   */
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

/**
 * SIGTERM the group, wait up to graceMs, SIGKILL what is left. Resolves true once the group is empty.
 * Windows: every probe and signal first asks leaderExited. While Node has not reported the exit, its
 * own handle to the process is open (libuv closes it only when it delivers the exit, and no JS runs
 * in between: exitCode is set in that callback), and Windows does not reuse the pid of a process
 * with an open handle; taskkill runs synchronously right after the check, so no exit is delivered
 * between the two. Limits: an exited host's agents cannot be reached by pid on Windows (that needs a
 * Job Object), and taskkill /T walks parent pids, so a process whose recorded parent pid is the live
 * host's reused pid would be included.
 */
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

/** The engine groups an ended host left behind (./hostEngineGroups.ts), loaded on first use: only an ended host's
 * cleanup reaches it, so it stays out of the desktop boot chunk (bootBundle.test.ts budget). */
export const endRecordedEngineGroups = async (...args: Parameters<typeof import("./hostEngineGroups.ts").endRecordedEngineGroups>): Promise<number[]> =>
  (await import("./hostEngineGroups.ts")).endRecordedEngineGroups(...args);
