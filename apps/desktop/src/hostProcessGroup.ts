// Process-group helpers for the host supervisor: probe, signal and kill the group (POSIX) or process tree (Windows)
// a spawned host owns (split out of ./hostSupervisor.ts, which re-exports the public names). No Electron imports.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { hostRecordPath, parseHostRecord } from "./hostAttach.ts";
import { processIdentity } from "./hostOwnership.ts";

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

function signalGroup(pgid: number, signal: NodeJS.Signals, platform: NodeJS.Platform = process.platform): void {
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

/** How endRecordedEngineGroups reaches processes; tests pass fakes. */
export interface EngineGroupOps {
  readonly platform: NodeJS.Platform;
  readonly alive: (pgid: number) => boolean;
  readonly identity: (pid: number) => Promise<string | null>;
  readonly kill: (pgid: number) => void;
}

const platformEngineOps = (): EngineGroupOps => ({
  platform: process.platform,
  alive: (pgid) => groupAlive(pgid),
  identity: processIdentity,
  kill: (pgid) => signalGroup(pgid, "SIGKILL"),
});

/**
 * SIGKILLs the engine process groups an ended host recorded in <dataDir>/host.json (engineGroups,
 * crates/goat2-host-service host_process.rs GroupRecord). Engines (codex and the like) run in their own
 * groups, so the host-group signal never reaches them: the host ends them itself in its shutdown and
 * then removes host.json. A host.json still naming this host means its shutdown was cut short (the
 * app's grace ran out, or it crashed), and those engines would run on until the next host start
 * (server.rs kill_leftovers). Only a record of this very server start (its pid and the instance it
 * published, so a later host that got the same pid is never taken for it), and only a group whose
 * leader still has the recorded identity (start time + executable, as kill_leftovers), so a reused
 * group id is never signalled. POSIX only. The identity probes run at once under one deadline that
 * never waits for a probe to exit; each group is signalled right after its own probe matched (a result
 * kept while slower probes run could outlive its group), and nothing after the deadline. Resolves with
 * the groups signalled.
 */
export async function endRecordedEngineGroups(
  dataDir: string | undefined,
  hostPid: number,
  hostInstance: string | undefined,
  log: (line: string) => void,
  ops: EngineGroupOps = platformEngineOps(),
  deadlineMs = 3_000,
): Promise<number[]> {
  if (dataDir === undefined || ops.platform === "win32" || hostInstance === undefined || hostInstance === "") return [];
  let raw: unknown;
  let text: string;
  try {
    text = readFileSync(hostRecordPath(dataDir), "utf8");
    raw = JSON.parse(text);
  } catch {
    return [];
  }
  const record = parseHostRecord(text);
  if (record === null || record.pid !== hostPid || record.instance !== hostInstance) return [];
  const groups = (raw as { engineGroups?: unknown }).engineGroups;
  if (!Array.isArray(groups)) return [];
  const candidates: Array<{ pgid: number; identity: string }> = [];
  for (const group of groups as Array<{ pgid?: unknown; identity?: unknown }>) {
    const { pgid, identity } = group ?? {};
    if (typeof pgid !== "number" || !Number.isSafeInteger(pgid) || pgid <= 1 || pgid === hostPid || pgid === process.pid) continue;
    if (typeof identity !== "string" || identity === "" || !ops.alive(pgid)) continue;
    candidates.push({ pgid, identity });
  }
  if (candidates.length === 0) return [];
  const ended: number[] = [];
  let expired = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<"late">((resolveLate) => {
    timer = setTimeout(() => resolveLate("late"), deadlineMs);
  });
  const probe = async (group: { pgid: number; identity: string }): Promise<void> => {
    const now = await ops.identity(group.pgid).catch(() => null);
    if (expired || now !== group.identity) return;
    ops.kill(group.pgid);
    ended.push(group.pgid);
  };
  const outcome = await Promise.race([Promise.all(candidates.map(probe)).then(() => "done" as const), deadline]);
  clearTimeout(timer);
  if (outcome === "late") {
    expired = true;
    log(`some engine groups of host pid ${hostPid} not checked within ${deadlineMs} ms; left to the next host start`);
  }
  if (ended.length > 0) log(`ended engine groups ${ended.join(", ")} that host pid ${hostPid} left behind`);
  return [...ended];
}
