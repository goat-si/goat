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
import { spawn, type ChildProcess } from "node:child_process";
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
  type HostRecord,
} from "./hostAttach.ts";
import type { UpdateHostIdentity } from "./updates/stagedHostCompatibility.ts";
import { applyPasskeyBridgeEnv } from "./passkeys/passkeyBridgeEnv.ts";
import { ALREADY_RUNNING_EXIT, parseAnnounce, type HostAnnounce, type HostState, type HostSupervisorOptions, type ReplaceOutcome } from "./hostSupervisorContract.ts";
import { endRecordedEngineGroups, killGroup, sleep } from "./hostProcessGroup.ts";
import { shouldEmitDesktopHostStopped } from "./app/quitTrace.ts";

export { ALREADY_RUNNING_EXIT, parseAnnounce, type HostAnnounce, type HostPhase, type HostState, type HostSupervisorOptions, type ReplaceOutcome } from "./hostSupervisorContract.ts";
export { endRecordedEngineGroups, groupAlive, killGroup, type KillGroupOptions, type ProcessTreeOps } from "./hostProcessGroup.ts";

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
    phase: "stopped", pid: null, restarts: 0, lastExit: null, announce: null, stuckGroup: null,
    mode: null, token: null, owner: null, updateNeeded: false, replaceQueued: false, blockedBy: null, lastError: null,
  };
  #stopping = false;
  #stopPromise: Promise<void> | null = null;
  #generation = 0;
  // A temporarily absent host.json during another install is not permission to start our older binary.
  #observedRelease: string | null = null;
  #observedReleaseBlocked = false;
  /** Bumped by every look-up, stop and restart; a stale look-up acts on nothing. */
  #lookup = 0;
  #looking = false;
  #attachTimer: ReturnType<typeof setTimeout> | null = null;
  #blockedTimer: ReturnType<typeof setTimeout> | null = null;
  #clearWatch: (() => void) | null = null;
  #watchMod: typeof import("./hostErrorRedaction.ts") | null = null;
  #watchLoading: Promise<typeof import("./hostErrorRedaction.ts")> | null = null;
  #timedOutGeneration: number | null = null;
  #blockedTries = 0;
  /** A detach request in flight; stop() waits for it. */
  #detaching: Promise<boolean> | null = null;
  #releasingForUpdate = false;
  /** /health identity of the host process being started (dataDir only). */
  #healthIdentity: { readonly pid: unknown; readonly instance: unknown } | null = null;
  /**
   * The record each spawned child published (its pid, port and token), as last seen: evidence that
   * survives a later failed read of host.json, so a read error is never taken for "never served".
   */
  #published = new WeakMap<ChildProcess, HostRecord>();
  #engineHosts = new Map<number, string>(); // pid -> instance of the host.json it published (engine cleanup)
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
    this.#watchLoading ??= import("./hostErrorRedaction.ts").then((m) => (this.#watchMod = m));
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
          if (probe.record.token === null) {
            this.#looking = false;
            // Answers as itself but gives no token: it cannot be used, and it holds the data dir.
            this.#waitBlocked(`host pid ${probe.record.pid} answers but its host.json has no token`);
            return;
          }
          const { canReplaceHost, hostReleaseChannel } = await import("./hostReleaseOrder.ts");
          if (lookup !== this.#lookup || this.#stopping) return;
          this.#looking = false;
          if (expected && hostReleaseChannel(probe.record.version) !== null &&
              (!this.#observedRelease || canReplaceHost(this.#observedRelease, probe.record.version))) {
            this.#observedRelease = probe.record.version;
            this.#observedReleaseBlocked = !canReplaceHost(this.#observedRelease, expected);
          }
          this.#attach(probe.record, mismatch);
          if (mismatch && canReplaceHost(probe.record.version, expected) && this.#opts.autoReplaceOwnerId && !this.#stopping && this.#state.mode === "attached") {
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
        ...(record.owner === "service" ? { serviceVersion: record.version } : {}),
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

  #clearReadyTimer(): void {
    this.#clearWatch?.();
    this.#clearWatch = null;
  }

  #watchStart(generation: number, child: ChildProcess): void {
    let cancelled = false;
    const chunks: string[] = [];
    let ended = false;
    const onData = (b: Buffer) => chunks.push(b.toString("utf8"));
    const onEnd = () => { ended = true; };
    const offEarly = () => { child.stderr?.off("data", onData); child.stderr?.off("end", onEnd); };
    this.#clearWatch = () => { cancelled = true; offEarly(); };
    const attach = (mod: typeof import("./hostErrorRedaction.ts"), early: string[]) => {
      if (generation !== this.#generation) return;
      const clearTimer = mod.attachHostStartWatch({
        stderr: child.stderr, earlyChunks: early, isCurrent: () => generation === this.#generation,
        activeToken: () => this.#state.token, onError: (line) => this.#set({ lastError: line }),
        readyTimeoutMs: cancelled ? 0 : (this.#opts.readyTimeoutMs ?? 30_000),
        onTimeout: (fallback) => {
          if (generation !== this.#generation || this.#stopping || this.#state.phase !== "starting" || this.#healthy) return;
          this.#timedOutGeneration = generation;
          const reason = this.#state.lastError ?? fallback;
          this.#log(`host start timed out: ${reason}`);
          const hung = this.#child;
          this.#child = null;
          this.#set({ phase: "start-timeout", pid: null, announce: null, token: null, lastError: reason });
          if (hung?.pid !== undefined) {
            this.#recoveryActive = true;
            this.#recovering = this.#endGroup(hung.pid, exitSeen(hung)).then(() => undefined).finally(() => { this.#recoveryActive = false; });
          }
        },
      });
      if (cancelled) clearTimer(); else this.#clearWatch = clearTimer;
    };
    if (this.#watchMod !== null) { attach(this.#watchMod, []); return; }
    child.stderr?.on("data", onData);
    child.stderr?.once("end", onEnd);
    void (this.#watchLoading ??= import("./hostErrorRedaction.ts").then((m) => (this.#watchMod = m))).then((mod) => {
      offEarly();
      attach(mod, ended ? [...chunks, "\n"] : chunks);
    }, (error: unknown) => {
      offEarly();
      this.#watchLoading = null;
      this.#log(`host start watch unavailable: ${String(error)}`);
    });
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
    this.#clearReadyTimer();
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
      const decision = child?.pid === undefined ? "signal" : await this.#decideEnd(child, child.pid, this.#childExited);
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
        // The host stopped itself or could not be asked; the group signal ends what is left, then its engines.
        this.#set({ phase: "stopping", intentionalStop: true });
        const pgid = child.pid;
        const empty = await (this.#opts.killGroup ?? killGroup)(pgid, this.#opts.stopGraceMs ?? 5_000, this.#opts.killWaitMs, { leaderExited: exitSeen(child) });
        if (empty) {
          await this.#childExited;
        } else {
          // Quitting ends the work but must not hang: a host stuck in the kernel may never report its exit.
          this.#log(`host group ${pgid} still has processes after SIGKILL; quitting without it`);
          await Promise.race([this.#childExited, sleep(this.#opts.killWaitMs ?? 2_000)]);
        }
        await endRecordedEngineGroups(this.#opts.dataDir, pgid, this.#engineHosts.get(pgid), (line) => this.#log(line));
      }
      // A crash cleanup that was already running finishes before we report stopped.
      await this.#recovering;
      // An attached host was never ours: only disconnected.
      this.#set({ phase: "stopped", pid: null, mode: null, intentionalStop: true });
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
    const { readBusyThreads } = await import("./hostLifecycleClient.ts");
    const work = await readBusyThreads(announce.port, token, timeoutMs);
    return this.#child === child && this.#state.mode === "owned" ? work : null;
  }

  /**
   * Running work on an attached host (e.g. a background service host): queries GET /lifecycle
   * with the host bearer token while attached and ready, returning null if unavailable or changed.
   */
  async attachedWorkStatus(timeoutMs = 1_500): Promise<{ readonly busyThreads: number } | null> {
    const { mode, phase, token, announce, pid } = this.#state;
    if (mode !== "attached" || phase !== "ready" || token === null || announce?.port == null) return null;
    const { readBusyThreads } = await import("./hostLifecycleClient.ts");
    const work = await readBusyThreads(announce.port, token, timeoutMs);
    return this.#state.mode === "attached" && this.#state.phase === "ready" &&
      this.#state.pid === pid && this.#state.announce?.port === announce.port ? work : null;
  }

  /**
   * "Keep running in the background": the owned host detaches (ignores the app's stdin closing,
   * becomes owner "service" in host.json) and this supervisor lets go of it, so stop() and quitting
   * send it nothing. A later app start attaches to it. False when the host refused or did not answer.
   */
  async detachAndRelease(timeoutMs = 3_000): Promise<boolean> {
    return this.#releaseHost(timeoutMs, null);
  }

  /** Keep the app-owned host alive across a UI swap, without converting it into a service.
   * A service or already attached host needs only its authenticated identity to stay the same. */
  async releaseForUpdate(identity: UpdateHostIdentity): Promise<boolean> {
    if (this.#state.pid !== identity.pid || this.#state.phase !== "ready" || !this.#opts.dataDir) return false;
    this.cancelReplaceWhenIdle();
    if (this.#stopping || this.#restartInProgress || this.#detaching) return false;
    const record = readHostRecord(this.#opts.dataDir);
    if (!record || record.pid !== identity.pid || record.instance !== identity.instance ||
        record.token !== this.#state.token || record.port !== this.#state.announce?.port || !await answersAs(record)) return false;
    if (this.#state.pid !== identity.pid || this.#stopping || this.#restartInProgress || this.#detaching) return false;
    if (this.#state.mode === "attached") return true;
    return this.#releaseHost(3_000, identity);
  }

  async #releaseHost(timeoutMs: number, forUpdate: UpdateHostIdentity | null): Promise<boolean> {
    if (this.#detaching !== null) return !forUpdate && !this.#releasingForUpdate && this.#detaching;
    // A stop or restart owns the host's next step.
    if (this.#stopping || this.#restartInProgress !== null) return false;
    const { mode, token, announce } = this.#state;
    const child = this.#child;
    const generation = this.#generation;
    if (mode !== "owned" || token === null || announce?.port == null || child === null) return false;
    const port = announce.port;
    this.#releasingForUpdate = forUpdate !== null;
    this.#detaching = (async () => {
      try {
        const endpoint = forUpdate ? "release-for-update" : "detach";
        const response = await fetch(`http://127.0.0.1:${port}/lifecycle/${endpoint}`, {
          method: "POST",
          headers: { authorization: `Bearer ${token}`, ...(forUpdate ? { "x-goat-host-instance": forUpdate.instance } : {}) },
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
      this.#set({ mode: "attached", owner: forUpdate ? "app" : "service" });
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
      this.#releasingForUpdate = false;
    });
    return this.#detaching;
  }

  /** Called only after the target is staged and the UI is committing its quit. The host
   * closes run admission while testing idle, so a run starting after a UI count cannot be lost. */
  async stopOwnedIfIdleForUpdate(targetVersion: string): Promise<boolean> {
    const child = this.#child;
    if (this.#state.mode !== "owned" || !child?.pid || !this.#opts.dataDir ||
        this.#stopping || this.#restartInProgress || this.#detaching) return false;
    const record = readHostRecord(this.#opts.dataDir);
    const target = `goat2-v${targetVersion}`;
    if (!record || record.pid !== child.pid || !record.token || record.token !== this.#state.token) return false;
    const { canReplaceHost, hostReleaseChannel } = await import("./hostReleaseOrder.ts");
    const sameChannel = hostReleaseChannel(record.version) !== null && hostReleaseChannel(record.version) === hostReleaseChannel(target);
    if (sameChannel && !canReplaceHost(record.version, target)) return false;
    const health = await healthOf(record);
    if (health?.version !== record.version || child !== this.#child || this.#detaching ||
        this.#stopping || this.#restartInProgress || this.#state.mode !== "owned") return false;
    const { stopForReplacement } = await import("./hostLifecycleClient.ts");
    // Same-channel updates prove forward order; cross-channel/preview switches already passed DesktopUpdates transition checks
    // and only stop this app's own idle child process.
    const replacementHeader = sameChannel ? target : record.version;
    const { status } = await stopForReplacement(record, replacementHeader);
    if (status !== 200 || (this.#child !== null && child !== this.#child)) return false;
    this.#stopping = true;
    return true;
  }


  /**
   * Whether the app may signal the group of the child it spawned. The host decides, under the one
   * lock that also decides a detach: asked over HTTP (accepted: it stops itself, and the group
   * signal only cleans up what is left; refused: detached), or, when it does not answer, by closing
   * its stdin (an owned host stops; a detached one keeps running). The group is signalled only
   * after the host agreed or exited: a host that did neither is left running ("leave"), since
   * nothing outside the host's own lock can tell a hung owned host from a detached one.
   */
  async #decideEnd(child: ChildProcess, pid: number, exited: Promise<void>): Promise<"detached" | "signal" | "leave"> {
    const grace = this.#opts.stopGraceMs ?? 5_000;
    if (this.#opts.dataDir === undefined) return "signal";
    // A detach needs this host's own token from the host.json it writes before it serves (and
    // keeps while it holds the data dir). A child never seen publishing one whose host.json is
    // absent or names another process (still starting, or stuck before it serves) cannot have
    // been detached. A read error or a file that does not parse proves nothing: the host decides.
    const read = readHostRecordState(this.#opts.dataDir);
    if (read.kind === "record" && read.record.pid === pid && read.record.token !== null) {
      this.#published.set(child, read.record); this.#engineHosts.set(pid, read.record.instance);
    }
    const record = this.#published.get(child) ?? null;
    if (record === null && read.kind !== "unreadable") return "signal";
    if (read.kind === "unreadable") this.#log(`host.json unreadable while ending host pid ${pid} (${read.error}); the host decides`);
    if (record !== null) {
      const { askHostToStop } = await import("./hostLifecycleClient.ts");
      const verdict = await askHostToStop(record);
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
      const [{ processIdentity, proveReplaceable }, { canReplaceHost }, { stopForReplacement }] = await Promise.all([
        import("./hostOwnership.ts"),
        import("./hostReleaseOrder.ts"),
        import("./hostLifecycleClient.ts"),
      ]);
      if (this.#stopping || this.#state.mode !== "attached" || !stillWanted()) return;
      const proof = await proveReplaceable({ dataDir, ownerId });
      // The proof is about the host this app is attached to; if that changed meanwhile, nothing.
      const changed = proof.kind !== "refused" && proof.record.pid !== this.#state.pid;
      if (this.#stopping || this.#state.mode !== "attached" || changed) return;
      const bundled = this.#opts.expectedVersion;
      if (proof.kind !== "refused" && !canReplaceHost(proof.record.version, bundled)) {
        outcome = { kind: "refused", reason: "the bundled host is older, on a different release channel, or has no comparable version." };
        return;
      }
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
      const { status, busy } = await stopForReplacement(record, bundled ?? "");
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
      this.#set({ phase: "restarting", mode: null, pid: null, announce: null, token: null, owner: null, updateNeeded: false, intentionalRestart: true });
      const deadline = Date.now() + (this.#opts.stopGraceMs ?? 5_000) + 5_000;
      while (processAlive(record.pid) && Date.now() < deadline) await sleep(100);
      // The host stops its engines (own groups) itself. Only if its leader is still running, with the
      // identity host.json recorded (never a reused pid), is its group signalled.
      if (processAlive(record.pid) && (await processIdentity(record.pid)) === record.identity) {
        const empty = await (this.#opts.killGroup ?? killGroup)(record.pgid, this.#opts.stopGraceMs ?? 5_000, this.#opts.killWaitMs);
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
      this.#set({ phase: this.#state.phase === "stuck" ? "stuck" : "restarting", pid: null, announce: null, intentionalRestart: true });
      if (child?.pid !== undefined) {
        const decision = await this.#decideEnd(child, child.pid, exited);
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
    const engines = () => endRecordedEngineGroups(this.#opts.dataDir, pgid, this.#engineHosts.get(pgid), (line) => this.#log(line)).then(() => true);
    if (await kill(pgid, this.#opts.stopGraceMs ?? 5_000, this.#opts.killWaitMs, { leaderExited })) return engines();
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
        return engines();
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
    if (this.#observedRelease && this.#observedReleaseBlocked) {
      this.#waitBlocked(`A newer or different-channel host (${this.#observedRelease}) served this workspace; waiting for it to return.`);
      return;
    }
    const generation = ++this.#generation;
    this.#clearReadyTimer();
    this.#timedOutGeneration = null;
    this.#healthy = false;
    this.#reachedReady = false;
    this.#healthIdentity = null;
    this.#set({ phase: "starting", pid: null, announce: null, mode: "owned", token: null, owner: null, updateNeeded: false, lastError: null });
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
    }
    this.#watchStart(generation, child);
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
      this.#published.set(child, record); this.#engineHosts.set(record.pid, record.instance);
      this.#set({ token: record.token, owner: record.owner });
    }
    this.#clearReadyTimer();
    this.#reachedReady = true;
    this.#blockedTries = 0;
    this.#set({ blockedBy: null, lastError: null });
    this.#log("host ready");
    this.#set({ phase: "ready" });
  }

  #onExit(generation: number, reason: string, pid: number | null): void {
    if (generation !== this.#generation) return;
    this.#clearReadyTimer();
    if (this.#timedOutGeneration === generation) {
      this.#child = null;
      this.#set({ lastExit: reason, pid: null });
      return;
    }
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
    const previous = this.#state;
    const normalizedPatch = patch.phase === "ready" ? { ...patch, intentionalRestart: false, intentionalStop: false } : patch;
    this.#state = { ...previous, ...normalizedPatch };
    this.#opts.onState?.(this.#state);
    if (shouldEmitDesktopHostStopped(previous, this.#state)) {
      this.#opts.onHostStopped?.(this.#state);
    }
  }

  #log(line: string): void {
    this.#opts.log?.(line);
  }
}
