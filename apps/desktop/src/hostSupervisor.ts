// Supervises the goat2-host process for the Electron shell. No Electron imports here so the
// policy runs under plain `node --test` with fake hosts.
//
// - One server per machine (PRD /lifecycle, docs/DECISIONS.md 2026-11-29). With `dataDir` set,
//   start() first reads <dataDir>/host.json (./hostAttach.ts): a live host that answers as itself is
//   attached (mode "attached"), never killed and never started twice; only none / dead / silent
//   records lead to a spawn. An older host is replaced only with ownership proof and its own idle
//   decision; otherwise it stays attached and is shown as needing an update. A spawned host that finds the
//   data dir already served exits 75 (ALREADY_RUNNING_EXIT) and the supervisor looks again
//   (phase "blocked") instead of counting a crash. While attached, /health is checked every
//   attachWatchMs (one timer); a host that stops answering is looked up again.
// - The UI token is per server start: read from host.json (mode 0600) of the host that printed the
//   start line (same pid and generation), or of the attached host.
// - The host runs as its own process group (detached), so the agents it starts are in that group
//   or below it and one signal to -pgid reaches the whole tree the host owns.
// - Quitting ends this machine's work when the app owns the host (docs/structure/10_processes.md):
//   stop() sends SIGTERM to the group, then SIGKILL to whatever is left after the grace period. An
//   attached host is only disconnected, and so is a spawned host whose own server now says owner
//   "service" (detached through its route); stop() and restart() wait for a detach in flight.
// - A host that exits on its own is a crash: its leftover group is killed, then it is restarted
//   under GOAT v1's recovery policy, lifted verbatim in ./backend/DesktopBackendRecoveryPolicy.ts
//   (jittered 1 s .. 30 s, at most 5 restarts per 10 minutes, then a crash-loop pause; delay index
//   record.attempt - 1 as v1 DesktopBackendManager.ts:722).
//   Exception: a host that exits with code 0 before it ever got ready chose to exit (an empty stub
//   binary does this); restarting it cannot help, so it is left "exited" until Start Host.
// - A group that is still alive after SIGKILL (a process stuck in the kernel) stays owned: the
//   next host is held in phase "stuck" and SIGKILL is retried until the group is empty, so two
//   hosts never overlap. Quitting does not wait for it.
// - stdin stays an open pipe the shell never writes. If the shell dies without running stop(),
//   the host sees EOF and exits (host-side rule, lane E).
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import type { Writable } from "node:stream";
import {
  emptyRecoveryRecord,
  recordRestart,
  restartDelayMs,
  type RecoveryRecord,
} from "./backend/DesktopBackendRecoveryPolicy.ts";
import {
  answersAs,
  healthOf,
  probeHost,
  processAlive,
  readHostRecord,
  readHostRecordState,
  type HostOwner,
  type HostRecord,
} from "./hostAttach.ts";
import { processIdentity, proveReplaceable, type ReplaceProof } from "./hostOwnership.ts";
import { applyPasskeyBridgeEnv } from "./passkeys/passkeyBridgeEnv.ts";
import type { PasskeyBridgeConnection } from "./passkeys/types.ts";

/** goat2-host's exit code when another host already serves the data dir (server.rs ALREADY_RUNNING_EXIT). */
export const ALREADY_RUNNING_EXIT = 75;

export type HostPhase =
  | "starting"
  | "ready"
  | "restarting"
  | "blocked"
  | "stuck"
  | "crash-loop"
  | "exited"
  | "stopping"
  | "stopped";

export interface HostState {
  readonly phase: HostPhase;
  readonly pid: number | null;
  /** Restarts counted inside the current recovery window. */
  readonly restarts: number;
  /** "code=1", "signal=SIGSEGV", "spawn error: ENOENT", ... */
  readonly lastExit: string | null;
  /** The host's start line for the current process, once printed. */
  readonly announce: HostAnnounce | null;
  /** Process group of an ended host that is still alive after SIGKILL; no new host starts meanwhile. */
  readonly stuckGroup: number | null;
  /** "owned": this app started the host. "attached": it was already running (service or headless). */
  readonly mode: "owned" | "attached" | null;
  /** UI token of the current server start (from host.json); null until known. */
  readonly token: string | null;
  readonly owner: HostOwner | null;
  /** The attached host runs another version than the one this app ships. */
  readonly updateNeeded: boolean;
  /** "Restart GOAT host" waits for the attached host's running work to finish, then replaces it. */
  readonly replaceQueued: boolean;
  /** Why the app is waiting instead of starting a host (phase "blocked"); null otherwise. */
  readonly blockedBy: string | null;
}

/** What "Restart GOAT host" did with an attached host. */
export type ReplaceOutcome = ReplaceProof | { readonly kind: "replaced"; readonly previousPid: number };

/** First JSON line the host prints on stdout (owner contract 2026-11-28). */
export interface HostAnnounce {
  readonly wsUrl: string;
  readonly mcpUrl: string | null;
  readonly port: number | null;
  readonly generation: number | string | null;
}

/** Parses one stdout line; null when it is not the start line. */
export function parseAnnounce(line: string): HostAnnounce | null {
  const text = line.trim();
  if (!text.startsWith("{")) return null;
  try {
    const value = JSON.parse(text) as Record<string, unknown>;
    if (typeof value.wsUrl !== "string") return null;
    return {
      wsUrl: value.wsUrl,
      mcpUrl: typeof value.mcpUrl === "string" ? value.mcpUrl : null,
      port: typeof value.port === "number" ? value.port : null,
      generation: typeof value.generation === "number" || typeof value.generation === "string" ? value.generation : null,
    };
  } catch {
    return null;
  }
}

export interface HostSupervisorOptions {
  readonly command: string;
  readonly args?: ReadonlyArray<string>;
  readonly env: NodeJS.ProcessEnv;
  /**
   * Adds host-only variables to the copy of env each spawn gets (macOS allocator settings,
   * backend/hostMallocEnv.ts); env itself is shared with other launchers and stays as it is.
   */
  readonly prepareSpawnEnv?: (env: NodeJS.ProcessEnv) => void;
  readonly cwd?: string;
  /** The host's data dir: enables attach-or-spawn and the token from host.json. */
  readonly dataDir?: string;
  /** Version of the host this app ships (`goat2-host version`); null/absent = do not compare. */
  readonly expectedVersion?: string | null;
  /** This app install's owner id; replace a mismatched host only when it is proven ours and idle. */
  readonly autoReplaceOwnerId?: string;
  /** How often an attached host's /health is checked (default 5 s). */
  readonly attachWatchMs?: number;
  /** First wait before looking again after a spawned host found the data dir served (default 1 s). */
  readonly blockedRetryMs?: number;
  /**
   * /health of the host that printed this start line. Polled only after the start line, so a 200
   * always comes from the announced host (no latched answer from whatever held the port earlier).
   */
  readonly healthUrl: (announce: HostAnnounce) => string;
  /** Receives the host's stdout and stderr. */
  readonly output?: Writable;
  readonly log?: (line: string) => void;
  readonly onState?: (state: HostState) => void;
  readonly stopGraceMs?: number;
  readonly killWaitMs?: number;
  /** How often "Restart GOAT host … after the current runs finish" asks again (default 5 s). */
  readonly idleRetryMs?: number;
  /** How often a group that survived SIGKILL is signalled again (default 5 s). */
  readonly stuckRetryMs?: number;
  /** Overrides killGroup (tests simulate a group that survives SIGKILL). */
  readonly killGroup?: (pgid: number, graceMs: number, killWaitMs?: number, options?: KillGroupOptions) => Promise<boolean>;
  readonly healthIntervalMs?: number;
  /** Overrides v1's jittered delay (tests). */
  readonly restartDelayMs?: (attempt: number) => number;
  readonly now?: () => number;
  /** Optional supplier of the live macOS passkey bridge Unix socket and session bearer token. */
  readonly getPasskeyBridgeConnection?: () => PasskeyBridgeConnection | null;
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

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

/** leaderExited for a child this app spawned: Node sets exitCode or signalCode when it reports the exit. */
const exitSeen = (child: ChildProcess) => () => child.exitCode !== null || child.signalCode !== null;
const EXITED = () => true;

export class HostSupervisor {
  readonly #opts: HostSupervisorOptions;
  #child: ChildProcess | null = null;
  #childExited: Promise<void> = Promise.resolve();
  #restartTimer: ReturnType<typeof setTimeout> | null = null;
  #record: RecoveryRecord = emptyRecoveryRecord();
  #state: HostState = {
    phase: "stopped",
    pid: null,
    restarts: 0,
    lastExit: null,
    announce: null,
    stuckGroup: null,
    mode: null,
    token: null,
    owner: null,
    updateNeeded: false,
    replaceQueued: false,
    blockedBy: null,
  };
  #stopping = false;
  #stopPromise: Promise<void> | null = null;
  #generation = 0;
  /** Bumped by every look-up, stop and restart; a stale look-up acts on nothing. */
  #lookup = 0;
  #looking = false;
  #attachTimer: ReturnType<typeof setTimeout> | null = null;
  #blockedTimer: ReturnType<typeof setTimeout> | null = null;
  #blockedTries = 0;
  /** A detach request in flight; stop() waits for it. */
  #detaching: Promise<boolean> | null = null;
  /** /health identity of the host process being started (dataDir only). */
  #healthIdentity: { readonly pid: unknown; readonly instance: unknown } | null = null;
  /**
   * The record each spawned child published (its pid, port and token), as last seen: evidence that
   * survives a later failed read of host.json, so a read error is never taken for "never served".
   */
  #published = new WeakMap<ChildProcess, HostRecord>();
  /** Wakes every stuck-group wait (restart and crash recovery can each hold one). */
  readonly #stuckWakers = new Set<() => void>();

  constructor(options: HostSupervisorOptions) {
    this.#opts = options;
  }

  get state(): HostState {
    return this.#state;
  }

  /** Starts the host; also ends a crash-loop pause (the "Start Host" menu item). */
  start(): void {
    // A manual restart owns the next spawn until the old group is gone (it starts the new host).
    if (this.#restartInProgress !== null) return;
    this.#startFresh();
  }

  #startFresh(): void {
    // While a crashed host's group is still being cleaned, recovery owns the next spawn.
    if (this.#stopping || this.#child !== null || this.#recoveryActive) return;
    if (this.#looking || this.#state.mode === "attached") return;
    if (this.#restartTimer !== null) {
      clearTimeout(this.#restartTimer);
      this.#restartTimer = null;
    }
    // v1 DesktopBackendRecovery.reset: clear the budget, keep the slow-crash history.
    const { history, notifiedKey } = this.#record;
    this.#record = {
      ...emptyRecoveryRecord(),
      ...(history === undefined ? {} : { history }),
      ...(notifiedKey === undefined ? {} : { notifiedKey }),
    };
    this.#set({ restarts: 0 });
    this.#attachOrSpawn();
  }

  /** Attach to this data dir's live host, or start one (the only path to #spawn when dataDir is set). */
  #attachOrSpawn(): void {
    this.#clearBlocked();
    const dataDir = this.#opts.dataDir;
    if (dataDir === undefined) {
      this.#spawn();
      return;
    }
    const lookup = ++this.#lookup;
    this.#looking = true;
    this.#set({ phase: "starting", pid: null, announce: null, mode: null, token: null, owner: null, updateNeeded: false });
    void (async () => {
      try {
        const probe = await probeHost(dataDir);
        if (lookup !== this.#lookup || this.#stopping) return;
        if (probe.kind === "live") {
          const expected = this.#opts.expectedVersion ?? null;
          const mismatch = expected !== null && probe.record.version !== expected;
          this.#looking = false;
          if (probe.record.token === null) {
            // Answers as itself but gives no token: it cannot be used, and it holds the data dir.
            this.#waitBlocked(`host pid ${probe.record.pid} answers but its host.json has no token`);
            return;
          }
          this.#attach(probe.record, mismatch);
          if (mismatch && this.#opts.autoReplaceOwnerId && !this.#stopping && this.#state.mode === "attached") {
            // Slice 2: replaced without asking once proven ours and idle; both ends are logged so a
            // restart seen in host.log can be traced to this app start (lane G P3 on 1f87891225).
            this.#log(`automatic replacement of host pid=${probe.record.pid} version=${probe.record.version} queued (replaced only when proven ours and idle)`);
            void this.replaceAttachedWhenIdle(this.#opts.autoReplaceOwnerId, false).then((outcome) => {
              const why = outcome.kind === "refused" ? `: ${outcome.reason}` : "";
              this.#log(`automatic replacement of host pid=${probe.record.pid}: ${outcome.kind}${why}`);
            });
          }
          return;
        }
        if (probe.kind === "legacy") {
          // An older goat2-host may have been started by hand: never signalled by the app. A start
          // below finds out whether it still holds the data dir (exit 75 -> blocked, named).
          this.#log(`host.json is from an older goat2-host (pid ${probe.record.pid}); starting a host to see whether it still holds the data dir`);
        }
        if (probe.kind === "silent") {
          this.#log(`host.json names pid ${probe.record.pid}, which does not answer on port ${probe.record.port}; starting a host`);
        }
        this.#looking = false;
        this.#spawn();
      } finally {
        if (lookup === this.#lookup) this.#looking = false;
      }
    })();
  }

  /** Blocked: look again later (1, 2, 4 ... 10 s), never spawning against an unchanged holder. */
  #waitBlocked(why: string): void {
    const delay = Math.min((this.#opts.blockedRetryMs ?? 1_000) * 2 ** this.#blockedTries, 10_000);
    this.#blockedTries += 1;
    this.#log(`${why}; looking again in ${delay} ms`);
    this.#set({ phase: "blocked", pid: null, mode: null, token: null, announce: null, blockedBy: why });
    this.#clearBlocked();
    this.#blockedTimer = setTimeout(() => {
      this.#blockedTimer = null;
      if (!this.#stopping && this.#child === null && !this.#recoveryActive) this.#attachOrSpawn();
    }, delay);
  }

  #attach(record: HostRecord, updateNeeded: boolean): void {
    this.#log(`attached to running host pid=${record.pid} port=${record.port} owner=${record.owner}${updateNeeded ? ` version=${record.version} (update needed)` : ""}`);
    this.#blockedTries = 0;
    this.#set({
      blockedBy: null,
      phase: "ready",
      pid: record.pid,
      mode: "attached",
      token: record.token,
      owner: record.owner,
      updateNeeded,
      announce: {
        wsUrl: `ws://127.0.0.1:${record.port}/ws`,
        mcpUrl: `http://127.0.0.1:${record.port}/mcp`,
        port: record.port,
        generation: record.generation,
      },
    });
    this.#watchAttached(record, this.#lookup, 0);
  }

  /** One timer while attached: a host that fails /health twice in a row is looked up again. */
  #watchAttached(record: HostRecord, lookup: number, misses: number): void {
    this.#attachTimer = setTimeout(() => {
      this.#attachTimer = null;
      void answersAs(record).then((ok) => {
        if (lookup !== this.#lookup || this.#stopping || this.#state.mode !== "attached") return;
        if (ok) return this.#watchAttached(record, lookup, 0);
        if (misses + 1 < 2) return this.#watchAttached(record, lookup, misses + 1);
        this.#log(`attached host pid=${record.pid} stopped answering; looking again`);
        // A restart queued for that host has nothing left to wait for.
        this.cancelReplaceWhenIdle();
        this.#set({ mode: null, announce: null, token: null, pid: null });
        this.#attachOrSpawn();
      });
    }, this.#opts.attachWatchMs ?? 5_000);
  }

  #clearBlocked(): void {
    if (this.#blockedTimer !== null) {
      clearTimeout(this.#blockedTimer);
      this.#blockedTimer = null;
    }
  }

  #endLookups(): void {
    this.#lookup += 1;
    this.#looking = false;
    this.#clearBlocked();
    if (this.#attachTimer !== null) {
      clearTimeout(this.#attachTimer);
      this.#attachTimer = null;
    }
  }

  /** Ends the host and everything in its process group. Idempotent. */
  stop(): Promise<void> {
    if (this.#stopPromise !== null) return this.#stopPromise;
    this.cancelReplaceWhenIdle();
    this.#stopping = true;
    this.#endLookups();
    for (const wake of this.#stuckWakers) wake();
    if (this.#restartTimer !== null) {
      clearTimeout(this.#restartTimer);
      this.#restartTimer = null;
    }
    this.#stopPromise = (async () => {
      // A detach in flight decides first whether the host is still ours to stop.
      if (this.#detaching !== null) await this.#detaching;
      // A restart in progress is ending the old group; it sees #stopping and starts nothing new.
      if (this.#restartInProgress !== null) await this.#restartInProgress;
      const child = this.#child;
      const decision = child?.pid === undefined ? "signal" : await this.#decideEnd(child, this.#childExited);
      if (child?.pid !== undefined && decision !== "signal") {
        // Refused (detached by its own route), or neither answered nor stopped: not ours to end.
        this.#log(
          decision === "detached"
            ? "host is detached; leaving it running"
            : `host pid ${child.pid} neither answered nor stopped when its stdin closed; leaving it running (goat2-host stop --data-dir ends it)`,
        );
        this.#generation += 1;
        this.#child = null;
        this.#set({ mode: "attached", owner: decision === "detached" ? "service" : null });
      } else if (child?.pid !== undefined) {
        // The host stopped itself or could not be asked; the group signal ends what is left.
        this.#set({ phase: "stopping" });
        const pgid = child.pid;
        const empty = await (this.#opts.killGroup ?? killGroup)(pgid, this.#opts.stopGraceMs ?? 5_000, this.#opts.killWaitMs, {
          leaderExited: exitSeen(child),
        });
        if (empty) {
          await this.#childExited;
        } else {
          // Quitting ends the work but must not hang: a host stuck in the kernel may never report its exit.
          this.#log(`host group ${pgid} still has processes after SIGKILL; quitting without it`);
          await Promise.race([this.#childExited, sleep(this.#opts.killWaitMs ?? 2_000)]);
        }
      }
      // A crash cleanup that was already running finishes before we report stopped.
      await this.#recovering;
      // An attached host was never ours: only disconnected.
      this.#set({ phase: "stopped", pid: null, mode: null });
    })();
    return this.#stopPromise;
  }

  /**
   * Work on this machine that quitting would stop: busy threads of a host this app owns (GET
   * /lifecycle with the token). null when the host is not owned, not ready or does not answer.
   */
  async workStatus(timeoutMs = 1_500): Promise<{ readonly busyThreads: number } | null> {
    const { mode, phase, token, announce } = this.#state;
    const child = this.#child;
    if (mode !== "owned" || phase !== "ready" || token === null || announce?.port == null || child === null) return null;
    try {
      const response = await fetch(`http://127.0.0.1:${announce.port}/lifecycle`, {
        headers: { authorization: `Bearer ${token}` },
        signal: AbortSignal.timeout(timeoutMs),
      });
      if (response.status !== 200) {
        await response.body?.cancel();
        return null;
      }
      const body = (await response.json()) as { busyThreads?: unknown };
      // The count is about the host it was asked of: a restart meanwhile makes it unknown.
      if (this.#child !== child || this.#state.mode !== "owned") return null;
      return typeof body.busyThreads === "number" ? { busyThreads: body.busyThreads } : null;
    } catch {
      return null;
    }
  }

  /**
   * Running work on an attached host (e.g. a background service host): queries GET /lifecycle
   * with the host bearer token while attached and ready, returning null if unavailable or changed.
   */
  async attachedWorkStatus(timeoutMs = 1_500): Promise<{ readonly busyThreads: number } | null> {
    const { mode, phase, token, announce, pid } = this.#state;
    if (mode !== "attached" || phase !== "ready" || token === null || announce?.port == null) return null;
    try {
      const response = await fetch(`http://127.0.0.1:${announce.port}/lifecycle`, {
        headers: { authorization: `Bearer ${token}` },
        signal: AbortSignal.timeout(timeoutMs),
      });
      if (response.status !== 200) {
        await response.body?.cancel();
        return null;
      }
      const body = (await response.json()) as { busyThreads?: unknown };
      if (
        this.#state.mode !== "attached" ||
        this.#state.phase !== "ready" ||
        this.#state.pid !== pid ||
        this.#state.announce?.port !== announce.port
      ) {
        return null;
      }
      return typeof body.busyThreads === "number" ? { busyThreads: body.busyThreads } : null;
    } catch {
      return null;
    }
  }

  /**
   * "Keep running in the background": the owned host detaches (ignores the app's stdin closing,
   * becomes owner "service" in host.json) and this supervisor lets go of it, so stop() and quitting
   * send it nothing. A later app start attaches to it. False when the host refused or did not answer.
   */
  async detachAndRelease(timeoutMs = 3_000): Promise<boolean> {
    if (this.#detaching !== null) return this.#detaching;
    // A stop or restart owns the host's next step.
    if (this.#stopping || this.#restartInProgress !== null) return false;
    const { mode, token, announce } = this.#state;
    const child = this.#child;
    const generation = this.#generation;
    if (mode !== "owned" || token === null || announce?.port == null || child === null) return false;
    const port = announce.port;
    this.#detaching = (async () => {
      try {
        const response = await fetch(`http://127.0.0.1:${port}/lifecycle/detach`, {
          method: "POST",
          headers: { authorization: `Bearer ${token}` },
          signal: AbortSignal.timeout(timeoutMs),
        });
        await response.body?.cancel();
        if (response.status !== 200) return false;
      } catch {
        return false;
      }
      // The answer counts only for the host it was sent to, if that is still the current one.
      if (this.#child !== child || this.#generation !== generation) {
        this.#log("a detach answer arrived for a host that is no longer current; ignored");
        return false;
      }
      // Its exit is no longer ours to handle (no crash recovery, no kill on stop); it is watched
      // like any attached host, so its end is noticed and looked up again.
      this.#generation += 1;
      this.#child = null;
      this.#log("host detached: it keeps running after the app quits");
      this.#set({ mode: "attached", owner: "service" });
      const record = this.#opts.dataDir === undefined ? null : readHostRecord(this.#opts.dataDir);
      if (!this.#stopping) {
        // Its record now: watch it; without one, look it up afresh instead of trusting a state
        // nothing would correct.
        if (record !== null && record.pid === child.pid) this.#watchAttached(record, this.#lookup, 0);
        else this.#attachOrSpawn();
      }
      return true;
    })().finally(() => {
      this.#detaching = null;
    });
    return this.#detaching;
  }

  /**
   * Asks the host this app spawned to stop if it is still app-owned, at the port and with the
   * token of the record it published; the host decides against a detach under one lock
   * (lifecycle.rs). "stopping": accepted, it shuts itself down; "detached": refused, it is not ours
   * to end; "unreachable": no answer (the caller lets the host decide through its stdin).
   */
  async #askHostToStop(record: HostRecord): Promise<"stopping" | "detached" | "unreachable"> {
    if (record.token === null) return "unreachable";
    let status: number | null = null;
    try {
      const response = await fetch(`http://127.0.0.1:${record.port}/lifecycle/stop-if-owned`, {
        method: "POST",
        headers: { authorization: `Bearer ${record.token}` },
        signal: AbortSignal.timeout(1_500),
      });
      status = response.status;
      await response.body?.cancel().catch(() => undefined);
    } catch {
      // No answer (or the reply was lost).
    }
    if (status === 200) return "stopping";
    if (status === 409) return "detached";
    return "unreachable";
  }



  /**
   * Whether the app may signal the group of the child it spawned. The host decides, under the one
   * lock that also decides a detach: asked over HTTP (accepted: it stops itself, and the group
   * signal only cleans up what is left; refused: detached), or, when it does not answer, by closing
   * its stdin (an owned host stops; a detached one keeps running). The group is signalled only
   * after the host agreed or exited: a host that did neither is left running ("leave"), since
   * nothing outside the host's own lock can tell a hung owned host from a detached one.
   */
  async #decideEnd(child: ChildProcess, exited: Promise<void>): Promise<"detached" | "signal" | "leave"> {
    const pid = child.pid!;
    const grace = this.#opts.stopGraceMs ?? 5_000;
    if (this.#opts.dataDir === undefined) return "signal";
    // A detach needs this host's own token from the host.json it writes before it serves (and
    // keeps while it holds the data dir). A child never seen publishing one whose host.json is
    // absent or names another process (still starting, or stuck before it serves) cannot have
    // been detached. A read error or a file that does not parse proves nothing: the host decides.
    const read = readHostRecordState(this.#opts.dataDir);
    if (read.kind === "record" && read.record.pid === pid && read.record.token !== null) {
      this.#published.set(child, read.record);
    }
    const record = this.#published.get(child) ?? null;
    if (record === null && read.kind !== "unreadable") return "signal";
    if (read.kind === "unreadable") this.#log(`host.json unreadable while ending host pid ${pid} (${read.error}); the host decides`);
    if (record !== null) {
      const verdict = await this.#askHostToStop(record);
      if (verdict === "detached") return "detached";
      if (verdict === "stopping") {
        await Promise.race([exited, sleep(grace)]);
        return "signal";
      }
    }
    try {
      child.stdin?.end();
    } catch {
      // Already closed.
    }
    const gone = await Promise.race([exited.then(() => true), sleep(grace).then(() => false)]);
    return gone ? "signal" : "leave";
  }

  #idleTimer: ReturnType<typeof setTimeout> | null = null;
  #idleCancel: (() => void) | null = null;

  /**
   * "Restart GOAT host" on a host this app attached to (owner rule 2026-11-29, R-L slice 1b). The
   * host is replaced only when proven started by this app (hostOwnership.ts, v1's owner log
   * and runtime record) and idle, and the host makes the last decision itself (stop-if-idle, under
   * the lifecycle lock that also decides a detach). Then its proven group is cleaned and this app
   * starts its own host. Anything else changes nothing and says why.
   */
  replaceAttached(ownerId: string, stillWanted: () => boolean = () => true): Promise<ReplaceOutcome> {
    if (this.#stopping || this.#restartInProgress !== null) {
      return Promise.resolve({ kind: "refused", reason: "the host is already stopping or restarting." });
    }
    const dataDir = this.#opts.dataDir;
    if (this.#state.mode !== "attached" || dataDir === undefined) {
      return Promise.resolve({ kind: "refused", reason: "this app is not attached to a host it could replace." });
    }
    let outcome: ReplaceOutcome = { kind: "refused", reason: "the host changed meanwhile." };
    this.#restartInProgress = (async () => {
      const proof = await proveReplaceable({ dataDir, ownerId });
      // The proof is about the host this app is attached to; if that changed meanwhile, nothing.
      const changed = proof.kind !== "refused" && proof.record.pid !== this.#state.pid;
      if (this.#stopping || this.#state.mode !== "attached" || changed) return;
      if (proof.kind !== "proven") {
        outcome = proof;
        return;
      }
      const { record } = proof;
      // A queued restart that was cancelled while this attempt ran sends nothing.
      if (!stillWanted()) {
        outcome = { kind: "refused", reason: "cancelled." };
        return;
      }
      let status: number | null = null;
      let busy = 0;
      try {
        const response = await fetch(`http://127.0.0.1:${record.port}/lifecycle/stop-if-idle`, {
          method: "POST",
          headers: { authorization: `Bearer ${record.token}` },
          signal: AbortSignal.timeout(3_000),
        });
        status = response.status;
        if (status === 409) {
          const body = (await response.json().catch(() => ({}))) as { busyThreads?: unknown };
          busy = typeof body.busyThreads === "number" ? body.busyThreads : 0;
        } else {
          await response.body?.cancel().catch(() => undefined);
        }
      } catch {
        // No answer: nothing was accepted.
      }
      if (status === 409 && busy > 0) {
        outcome = { kind: "busy", record, busyThreads: busy };
        return;
      }
      if (status !== 200) {
        outcome = {
          kind: "refused",
          reason: status === 409 ? "the host refused: it is detached or already stopping." : "the host did not accept the stop.",
        };
        return;
      }
      // Accepted by the host: this app ends it and starts its own.
      this.#endLookups();
      this.#log(`replacing attached host pid=${record.pid} version=${record.version}: proven started by this app and idle`);
      this.#set({ phase: "restarting", mode: null, pid: null, announce: null, token: null, owner: null, updateNeeded: false });
      const deadline = Date.now() + (this.#opts.stopGraceMs ?? 5_000) + 5_000;
      while (processAlive(record.pid) && Date.now() < deadline) await sleep(100);
      // The host stops its engines (own groups) itself. Only if its leader is still running, with the
      // identity host.json recorded (never a reused pid), is its group signalled.
      if (processAlive(record.pid) && (await processIdentity(record.pid)) === record.identity) {
        const empty = await (this.#opts.killGroup ?? killGroup)(record.pgid!, this.#opts.stopGraceMs ?? 5_000, this.#opts.killWaitMs);
        if (!empty) this.#log(`replaced host group ${record.pgid} still has processes after SIGKILL`);
      }
      outcome = { kind: "replaced", previousPid: record.pid };
      if (!this.#stopping) this.#attachOrSpawn();
    })().finally(() => {
      this.#restartInProgress = null;
    });
    return this.#restartInProgress.then(() => outcome);
  }

  /**
   * Replace once no run is in flight ("after the current runs finish"): the proof is repeated every
   * idleRetryMs (default 5 s) while it reports busy. stop() or cancelReplaceWhenIdle() ends the wait.
   */
  replaceAttachedWhenIdle(ownerId: string, retryRefusal = true): Promise<ReplaceOutcome> {
    this.cancelReplaceWhenIdle();
    return new Promise((resolve) => {
      let refusedOnce = false;
      const cancel = () => {
        if (this.#idleTimer !== null) clearTimeout(this.#idleTimer);
        this.#idleTimer = null;
        this.#idleCancel = null;
        this.#set({ replaceQueued: false });
        resolve({ kind: "refused", reason: "cancelled." });
      };
      const attempt = () => {
        this.#idleTimer = null;
        const waitedFor = this.#state.pid;
        void this.replaceAttached(ownerId, () => this.#idleCancel === cancel).then((outcome) => {
          if (this.#idleCancel !== cancel) return;
          if (outcome.kind === "refused") {
            if (this.#state.mode !== "attached" || this.#state.pid !== waitedFor) {
              // The host it waited for is gone (stopped by hand, or replaced): nothing to restart.
              cancel();
              return;
            }
            if (retryRefusal && !refusedOnce && !this.#stopping) {
              // A host on its way out fails the proof before the attached watch notices: look once
              // more before telling the person it cannot be restarted.
              refusedOnce = true;
              this.#idleTimer = setTimeout(attempt, Math.max(this.#opts.idleRetryMs ?? 5_000, (this.#opts.attachWatchMs ?? 5_000) * 2 + 500));
              return;
            }
          } else {
            refusedOnce = false;
          }
          if (outcome.kind === "busy" && !this.#stopping) {
            this.#idleTimer = setTimeout(attempt, this.#opts.idleRetryMs ?? 5_000);
            return;
          }
          this.#idleCancel = null;
          this.#set({ replaceQueued: false });
          resolve(outcome);
        });
      };
      this.#idleCancel = cancel;
      this.#set({ replaceQueued: true });
      attempt();
    });
  }

  cancelReplaceWhenIdle(): void {
    this.#idleCancel?.();
  }

  #restartInProgress: Promise<void> | null = null;

  /**
   * Ends the running host and its whole group on purpose, then starts a fresh one (menu "Restart
   * Host…", e.g. to pick up a login-shell PATH that arrived after the host started). Not a crash:
   * the old host's exit is ignored and the recovery budget is reset as by start().
   */
  restart(): Promise<void> {
    if (this.#stopping) return Promise.resolve();
    if (this.#state.mode === "attached") {
      // Not ours to end (a service or a headless host); `goat2-host service` restarts a service.
      this.#log("restart ignored: the host is attached, not started by this app");
      return Promise.resolve();
    }
    if (this.#restartInProgress !== null) return this.#restartInProgress;
    this.#restartInProgress = (async () => {
      // A detach in flight decides first whether the host is still ours to restart.
      if (this.#detaching !== null) await this.#detaching;
      if (this.#state.mode === "attached" || this.#stopping) return;
      // Take the current child before any further await: its exit is no longer a crash (new
      // generation), so crash recovery cannot start a replacement meanwhile, and everything below
      // acts on this child only.
      this.#endLookups();
      if (this.#restartTimer !== null) {
        clearTimeout(this.#restartTimer);
        this.#restartTimer = null;
      }
      const child = this.#child;
      const exited = this.#childExited;
      this.#generation += 1;
      this.#child = null;
      this.#log("host restart requested");
      // A crash cleanup holding a group that survived SIGKILL keeps showing "stuck" until it is gone.
      this.#set({ phase: this.#state.phase === "stuck" ? "stuck" : "restarting", pid: null, announce: null });
      if (child?.pid !== undefined) {
        const decision = await this.#decideEnd(child, exited);
        if (decision !== "signal") {
          // Detached (use it attached) or neither answered nor stopped (look it up again: it holds
          // the data dir, and the blocked state names it). Not ours to end either way.
          this.#log(
            decision === "detached"
              ? "restart: the host is detached; attaching instead of restarting it"
              : `restart: host pid ${child.pid} neither answered nor stopped; leaving it running`,
          );
          if (!this.#stopping) this.#attachOrSpawn();
          return;
        }
        await this.#endGroup(child.pid, exitSeen(child));
      }
      await this.#recovering;
      if (this.#stopping) return;
      this.#startFresh();
    })().finally(() => {
      this.#restartInProgress = null;
    });
    return this.#restartInProgress;
  }

  /**
   * Ends an ended host's group before anything new starts. If it survives SIGKILL it stays owned
   * (phase "stuck", stuckGroup) and is signalled again every stuckRetryMs until it is empty; stop()
   * ends the wait. Resolves true once the group is empty.
   */
  async #endGroup(pgid: number, leaderExited: () => boolean): Promise<boolean> {
    const kill = this.#opts.killGroup ?? killGroup;
    if (await kill(pgid, this.#opts.stopGraceMs ?? 5_000, this.#opts.killWaitMs, { leaderExited })) return true;
    this.#log(`host group ${pgid} still has processes after SIGKILL; holding the next host until it is gone`);
    const resume = this.#state.phase;
    this.#set({ phase: "stuck", stuckGroup: pgid });
    while (!this.#stopping) {
      await new Promise<void>((resolve) => {
        const wake = () => {
          clearTimeout(timer);
          this.#stuckWakers.delete(wake);
          resolve();
        };
        const timer = setTimeout(wake, this.#opts.stuckRetryMs ?? 5_000);
        this.#stuckWakers.add(wake);
      });
      if (this.#stopping) break;
      if (await kill(pgid, 0, this.#opts.killWaitMs, { leaderExited })) {
        this.#log(`host group ${pgid} is gone`);
        this.#set({ phase: resume, stuckGroup: null });
        return true;
      }
    }
    this.#log(`quitting with host group ${pgid} still alive`);
    return false;
  }

  #recovering: Promise<void> = Promise.resolve();
  #recoveryActive = false;
  /** Per host process: /health answered 200, and whether "ready" (start line + 200) was reached. */
  #healthy = false;
  #reachedReady = false;

  #spawn(): void {
    const generation = ++this.#generation;
    this.#healthy = false;
    this.#reachedReady = false;
    this.#healthIdentity = null;
    this.#set({ phase: "starting", pid: null, announce: null, mode: "owned", token: null, owner: null, updateNeeded: false });
    let child: ChildProcess;
    try {
      const spawnEnv =
        this.#opts.getPasskeyBridgeConnection || this.#opts.prepareSpawnEnv
          ? (() => {
              const copy: NodeJS.ProcessEnv = { ...this.#opts.env };
              this.#opts.prepareSpawnEnv?.(copy);
              if (this.#opts.getPasskeyBridgeConnection) applyPasskeyBridgeEnv(copy, this.#opts.getPasskeyBridgeConnection());
              return copy;
            })()
          : this.#opts.env;
      child = spawn(this.#opts.command, [...(this.#opts.args ?? [])], {
        cwd: this.#opts.cwd,
        env: spawnEnv,
        windowsHide: true,
        detached: true,
        stdio: ["pipe", "pipe", "pipe"],
      });
    } catch (error) {
      this.#onExit(generation, `spawn error: ${(error as Error).message}`, null);
      return;
    }
    this.#child = child;
    let exited!: () => void;
    this.#childExited = new Promise<void>((resolve) => (exited = resolve));
    if (this.#opts.output !== undefined) {
      child.stdout?.pipe(this.#opts.output, { end: false });
      child.stderr?.pipe(this.#opts.output, { end: false });
    } else {
      child.stderr?.resume();
    }
    let pending = "";
    child.stdout?.on("data", (chunk: Buffer) => {
      if (this.#state.announce !== null || generation !== this.#generation) return;
      pending += chunk.toString("utf8");
      let newline = pending.indexOf("\n");
      while (newline !== -1) {
        const announce = parseAnnounce(pending.slice(0, newline));
        pending = pending.slice(newline + 1);
        if (announce !== null) {
          pending = "";
          this.#log(`host announced ${announce.wsUrl}`);
          this.#set({ announce });
          void this.#waitReady(generation, announce);
          return;
        }
        newline = pending.indexOf("\n");
      }
      if (pending.length > 64 * 1024) pending = "";
    });
    // EPIPE on our end of stdin after the host exits must not crash the shell.
    child.stdin?.on("error", () => {});
    let settled = false;
    const settle = (reason: string) => {
      if (settled) return;
      settled = true;
      exited();
      this.#onExit(generation, reason, child.pid ?? null);
    };
    child.once("error", (error) => {
      // Spawn failures (ENOENT, EACCES) arrive here without an "exit".
      if (child.pid === undefined) settle(`spawn error: ${(error as NodeJS.ErrnoException).code ?? error.message}`);
    });
    child.once("exit", (code, signal) => settle(signal !== null ? `signal=${signal}` : `code=${code}`));
    if (child.pid !== undefined) {
      this.#log(`host started pid=${child.pid}`);
      this.#set({ pid: child.pid });
    }
  }

  /** Polls the announced host's /health until it answers exactly 200 (redirects are not followed). */
  async #waitReady(generation: number, announce: HostAnnounce): Promise<void> {
    const step = this.#opts.healthIntervalMs ?? 200;
    const url = this.#opts.healthUrl(announce);
    while (generation === this.#generation && this.#child !== null && this.#state.phase === "starting") {
      try {
        const response = await fetch(url, { redirect: "manual", signal: AbortSignal.timeout(2_000) });
        if (response.status === 200 && this.#opts.dataDir !== undefined) {
          // Which process answered: must be the one whose host.json gives the token.
          try {
            const body = (await response.json()) as Record<string, unknown>;
            this.#healthIdentity = { pid: body.pid, instance: body.instance };
          } catch {
            this.#healthIdentity = null;
          }
        } else {
          await response.body?.cancel();
        }
        if (response.status === 200 && generation === this.#generation) {
          this.#healthy = true;
          this.#maybeReady(generation);
          // Still starting only while this process's host.json (and its token) is not readable yet.
          if (this.#state.phase !== "starting") return;
        }
      } catch {
        // Not listening yet.
      }
      await sleep(step);
    }
  }

  /** Ready = the start line and /health 200, both from the current host process (owner contract). */
  #maybeReady(generation: number): void {
    if (generation !== this.#generation || this.#state.phase !== "starting") return;
    if (!this.#healthy || this.#state.announce === null) return;
    if (this.#opts.dataDir !== undefined && this.#state.token === null) {
      // The token of this server start, from the host.json this very process wrote, and the
      // /health that answered is that same process (pid, instance, port, generation).
      const record = readHostRecord(this.#opts.dataDir);
      const child = this.#child;
      const announce = this.#state.announce;
      const health = this.#healthIdentity;
      if (
        record === null ||
        record.legacy ||
        record.token === null ||
        child === null ||
        record.pid !== child.pid ||
        String(record.generation) !== String(announce.generation) ||
        (announce.port !== null && record.port !== announce.port) ||
        health === null ||
        health.pid !== record.pid ||
        health.instance !== record.instance
      ) {
        this.#healthy = false;
        return;
      }
      this.#published.set(child, record);
      this.#set({ token: record.token, owner: record.owner });
    }
    this.#reachedReady = true;
    this.#blockedTries = 0;
    this.#set({ blockedBy: null });
    this.#log("host ready");
    this.#set({ phase: "ready" });
  }

  #onExit(generation: number, reason: string, pid: number | null): void {
    if (generation !== this.#generation) return;
    const wasUp = this.#reachedReady;
    this.#child = null;
    this.#log(`host exited ${reason}`);
    if (this.#stopping) {
      this.#set({ lastExit: reason, pid: null });
      return;
    }
    if (reason === `code=${ALREADY_RUNNING_EXIT}` && this.#opts.dataDir !== undefined) {
      // Another host holds the data dir: attach to it once it answers. Not a crash. The holder
      // host.json names now is remembered, so an unchanged holder is waited for, not respawned at.
      // Each later look-up may start a host again (the store lock decides), at a growing interval.
      const holder = readHostRecord(this.#opts.dataDir);
      this.#set({ lastExit: reason });
      this.#waitBlocked(
        holder?.legacy
          ? `an older goat2-host (pid ${holder.pid}) serves this data dir; quit it to continue`
          : holder !== null
            ? `goat2-host pid ${holder.pid} holds this data dir but does not answer as its host.json`
            : "another goat2-host holds this data dir",
      );
      return;
    }
    if (reason === "code=0" && !wasUp) {
      this.#log("host exited cleanly before it was ready; not restarting");
      this.#set({ phase: "exited", lastExit: reason, pid: null });
      this.#recoveryActive = true;
      this.#recovering = (pid === null ? Promise.resolve(true) : this.#endGroup(pid, EXITED))
        .then(() => undefined)
        .finally(() => {
          this.#recoveryActive = false;
        });
      return;
    }
    // Show the host as down right away; cleaning its leftover group can take the grace period.
    this.#set({ phase: "restarting", lastExit: reason, pid: null });
    this.#recoveryActive = true;
    this.#recovering = this.#recover(pid, generation).finally(() => {
      this.#recoveryActive = false;
    });
  }

  async #recover(pid: number | null, generation: number): Promise<void> {
    // Agents the dead host started are still in its group; the host ending ends that work.
    // Called once the host's exit was seen: on Windows its pid is no longer ours to signal.
    if (pid !== null) await this.#endGroup(pid, EXITED);
    if (this.#stopping || generation !== this.#generation) return;
    const now = (this.#opts.now ?? Date.now)();
    const previousKey = this.#record.notifiedKey;
    this.#record = recordRestart(this.#record, now, String(generation), this.#state.lastExit ?? "unknown");
    if (this.#record.notifiedKey !== undefined && this.#record.notifiedKey !== previousKey) {
      this.#log(`host keeps exiting with ${this.#record.notifiedKey} (slow crash pattern)`);
    }
    if (this.#record.pause !== null) {
      this.#log(`host crash loop: ${this.#record.attempts.length} restarts in 10 min, paused`);
      this.#set({ phase: "crash-loop", restarts: this.#record.attempts.length });
      return;
    }
    const attempt = this.#record.attempt;
    const delay = this.#opts.restartDelayMs?.(attempt - 1) ?? restartDelayMs(attempt - 1, Math.random());
    this.#log(`host restart ${attempt} in ${delay} ms`);
    this.#set({ phase: "restarting", restarts: this.#record.attempts.length });
    this.#restartTimer = setTimeout(() => {
      this.#restartTimer = null;
      // Look again first: a service that came up meanwhile is attached, not doubled.
      if (!this.#stopping) this.#attachOrSpawn();
    }, delay);
  }

  #set(patch: Partial<HostState>): void {
    this.#state = { ...this.#state, ...patch };
    this.#opts.onState?.(this.#state);
  }

  #log(line: string): void {
    this.#opts.log?.(line);
  }
}
