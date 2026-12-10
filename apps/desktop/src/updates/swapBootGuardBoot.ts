import { execFileSync, spawn } from "node:child_process";
import { lstatSync, mkdirSync, readFileSync, readlinkSync, rmdirSync, unlinkSync } from "node:fs";
import { join } from "node:path";

export const SWAP_LOCK_FILENAME = "swap.lock";
export const SWAP_LOCK_MUTEX_SUFFIX = ".mu";
export const SWAP_LOCK_MUTEX_STALE_MS = 5_000;
export const SWAP_LOCK_WAIT_TIMEOUT_MS = 15_000;
export const SWAP_LOCK_POLL_MS = 150;
export const SWAP_LOCK_NO_HELPER_GRACE_MS = 10_000;
export const SWAP_LOCK_TTL_MS = 1_020_000;

export interface SwapLockRecord {
  readonly generation: string;
  readonly helperPid: number | null;
  readonly helperStartId?: string;
  readonly oldPid: number;
  readonly targetPath: string;
  readonly targetVersion: string;
  readonly createdAtMs: number;
  readonly deadlineMs: number;
  readonly relaunchedAtMs?: number;
}

export interface BootGuardResult {
  readonly action: "proceed" | "exit";
  readonly reason: string;
  readonly cleanedStaleSingleton?: boolean;
  readonly cleanedStaleSwapLock?: boolean;
}

export interface BootGuardDeps {
  readonly platform?: NodeJS.Platform;
  readonly now?: () => number;
  readonly sleepSync?: (ms: number) => void;
  readonly isPidAlive?: (pid: number) => boolean;
  readonly readProcessComm?: (pid: number) => string | null;
  readonly getHostname?: () => string;
  readonly getEuid?: () => number | null;
  readonly spawnRelaunch?: (targetPath: string) => void;
  readonly log?: (line: string) => void;
}

function defaultSleepSync(ms: number): void {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, Math.max(1, Math.min(ms, 5_000)));
}

function defaultIsPidAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    return (e as NodeJS.ErrnoException)?.code === "EPERM";
  }
}

function defaultReadComm(pid: number, platform: NodeJS.Platform): string | null {
  if (!Number.isInteger(pid) || pid <= 0) return null;
  try {
    if (platform === "linux") return readlinkSync(`/proc/${pid}/exe`);
    if (platform === "darwin") {
      const out = execFileSync("ps", ["-o", "comm=", "-p", String(pid)], {
        encoding: "utf8",
        timeout: 2_000,
        stdio: ["ignore", "pipe", "ignore"],
        windowsHide: true,
      }).trim();
      return out.length > 0 ? out : null;
    }
  } catch { /* unreadable */ }
  return null;
}

function isGoatComm(comm: string | null): boolean {
  if (!comm) return false;
  const l = comm.toLowerCase();
  return l.includes("goat") || l.includes("electron");
}

export function parseSwapLockRecord(raw: unknown): SwapLockRecord | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
  const r = raw as Record<string, unknown>;
  if (
    typeof r["generation"] !== "string" || !r["generation"] ||
    (r["helperPid"] !== null && (typeof r["helperPid"] !== "number" || !Number.isSafeInteger(r["helperPid"]) || r["helperPid"] <= 0)) ||
    typeof r["oldPid"] !== "number" || !Number.isSafeInteger(r["oldPid"]) || r["oldPid"] <= 0 ||
    typeof r["targetPath"] !== "string" || !r["targetPath"] ||
    typeof r["targetVersion"] !== "string" || !r["targetVersion"] ||
    typeof r["createdAtMs"] !== "number" || !Number.isFinite(r["createdAtMs"]) ||
    typeof r["deadlineMs"] !== "number" || !Number.isFinite(r["deadlineMs"])
  ) return null;
  return {
    generation: r["generation"],
    helperPid: r["helperPid"] as number | null,
    ...(typeof r["helperStartId"] === "string" ? { helperStartId: r["helperStartId"] } : {}),
    oldPid: r["oldPid"],
    targetPath: r["targetPath"],
    targetVersion: r["targetVersion"],
    createdAtMs: r["createdAtMs"],
    deadlineMs: r["deadlineMs"],
    ...(typeof r["relaunchedAtMs"] === "number" && Number.isFinite(r["relaunchedAtMs"]) ? { relaunchedAtMs: r["relaunchedAtMs"] } : {}),
  };
}

function readLockSync(lockPath: string): SwapLockRecord | null | "missing" {
  try {
    return parseSwapLockRecord(JSON.parse(readFileSync(lockPath, "utf8")));
  } catch (e) {
    return (e as NodeJS.ErrnoException)?.code === "ENOENT" ? "missing" : null;
  }
}

function isStaleLock(rec: SwapLockRecord, nowMs: number, alive: (pid: number) => boolean): boolean {
  if (nowMs >= rec.deadlineMs) return true;
  if (rec.helperPid !== null) return !alive(rec.helperPid);
  return !alive(rec.oldPid) && nowMs - rec.createdAtMs > SWAP_LOCK_NO_HELPER_GRACE_MS;
}

/**
 * Kernel-atomic POSIX mkdir mutex (`swap.lock.mu`) serializing all read-check-mutate/unlink
 * critical sections on `swap.lock` across Node/Electron and `/bin/sh` swap helpers (C-Gate P1 #2).
 */
function withSwapLockMutexSync<T>(
  lockPath: string,
  now: () => number,
  sleep: (ms: number) => void,
  fn: () => T,
): T | null {
  const muPath = `${lockPath}${SWAP_LOCK_MUTEX_SUFFIX}`;
  const deadline = now() + 2_000;
  let acquired = false;
  while (now() <= deadline) {
    try {
      mkdirSync(muPath, { mode: 0o700 });
      acquired = true;
      break;
    } catch (e) {
      const code = (e as NodeJS.ErrnoException)?.code;
      if (code !== "EEXIST") return null;
      try {
        const st = lstatSync(muPath);
        if (now() - st.mtimeMs > SWAP_LOCK_MUTEX_STALE_MS) {
          try { rmdirSync(muPath); } catch { /* raced */ }
          continue;
        }
      } catch { /* vanished */ continue; }
      sleep(15);
    }
  }
  if (!acquired) return null;
  try {
    return fn();
  } finally {
    try { rmdirSync(muPath); } catch { /* ignore */ }
  }
}

function rmLockIfGen(lockPath: string, gen: string, now: () => number, sleep: (ms: number) => void): boolean {
  return withSwapLockMutexSync(lockPath, now, sleep, () => {
    const cur = readLockSync(lockPath);
    if (cur === "missing" || cur === null || cur.generation !== gen) return false;
    try { unlinkSync(lockPath); return true; } catch { return false; }
  }) === true;
}

export function cleanStalePosixSingletonLockSync(userDataDir: string, deps: BootGuardDeps = {}): boolean {
  const platform = deps.platform ?? process.platform;
  if (platform !== "darwin" && platform !== "linux") return false;
  if (platform === "linux") {
    const euid = deps.getEuid ? deps.getEuid() : (typeof process.geteuid === "function" ? process.geteuid() : null);
    if (euid === 0) {
      try { if (lstatSync(userDataDir).uid !== 0) return false; } catch { return false; }
    }
  }
  let target: string;
  try { target = readlinkSync(join(userDataDir, "SingletonLock")); } catch { return false; }
  const dash = target.lastIndexOf("-");
  const pid = dash > 0 ? Number.parseInt(target.slice(dash + 1), 10) : NaN;
  if (!Number.isInteger(pid) || pid <= 0) return false;
  const alive = deps.isPidAlive ?? defaultIsPidAlive;
  const readComm = deps.readProcessComm ?? ((p: number) => defaultReadComm(p, platform));
  const stale = !alive(pid) || ((() => { const c = readComm(pid); return c !== null && !isGoatComm(c); })());
  if (!stale) return false;
  for (const name of ["SingletonLock", "SingletonCookie", "SingletonSocket"]) {
    try { unlinkSync(join(userDataDir, name)); } catch { /* absent */ }
  }
  deps.log?.(`boot-guard: removed stale POSIX SingletonLock (${target})`);
  return true;
}

export function guardBootDuringActiveSwapSync(
  userDataDir: string,
  _execPath: string,
  currentVersion: string,
  deps: BootGuardDeps = {},
): BootGuardResult {
  const platform = deps.platform ?? process.platform;
  const now = deps.now ?? Date.now;
  const sleep = deps.sleepSync ?? defaultSleepSync;
  const alive = deps.isPidAlive ?? defaultIsPidAlive;
  const lockPath = join(userDataDir, "updates", SWAP_LOCK_FILENAME);
  let cleanedStaleSwapLock = false;
  const init = readLockSync(lockPath);
  if (init !== "missing") {
    if (init === null) {
      // Never unlink a potentially in-flight unreadable lock unless it aged past the grace window.
      let mtimeMs = now();
      try { mtimeMs = lstatSync(lockPath).mtimeMs; } catch { /* absent */ }
      if (now() - mtimeMs > SWAP_LOCK_NO_HELPER_GRACE_MS) {
        cleanedStaleSwapLock = withSwapLockMutexSync(lockPath, now, sleep, () => {
          if (readLockSync(lockPath) !== null) return false;
          try {
            if (now() - lstatSync(lockPath).mtimeMs <= SWAP_LOCK_NO_HELPER_GRACE_MS) return false;
            unlinkSync(lockPath);
            return true;
          } catch { return false; }
        }) === true;
      } else {
        return { action: "exit", reason: "swap-lock-unreadable-fail-closed" };
      }
    } else if (isStaleLock(init, now(), alive)) {
      cleanedStaleSwapLock = rmLockIfGen(lockPath, init.generation, now, sleep);
    } else if (init.relaunchedAtMs === undefined) {
      // Active swap lock (even if versions match): wait without acquiring SingletonLock until swap completes.
      const deadline = now() + SWAP_LOCK_WAIT_TIMEOUT_MS;
      while (now() < deadline) {
        sleep(SWAP_LOCK_POLL_MS);
        const cur = readLockSync(lockPath);
        if (cur === "missing") return { action: "exit", reason: "swap-completed-during-wait" };
        if (cur !== null && isStaleLock(cur, now(), alive)) {
          rmLockIfGen(lockPath, cur.generation, now, sleep);
          if (platform === "darwin" && init.targetPath.endsWith(".app")) {
            if (deps.spawnRelaunch) deps.spawnRelaunch(init.targetPath);
            else try { spawn("open", ["-n", init.targetPath], { detached: true, stdio: "ignore", windowsHide: true }).unref(); } catch { /* best effort */ }
          }
          return { action: "exit", reason: "swap-helper-exited-during-wait", cleanedStaleSwapLock: true };
        }
      }
      return { action: "exit", reason: "swap-wait-timeout-fail-closed" };
    }
  }
  const cleanedStaleSingleton = cleanStalePosixSingletonLockSync(userDataDir, deps);
  return {
    action: "proceed",
    reason: "ok",
    ...(cleanedStaleSingleton ? { cleanedStaleSingleton } : {}),
    ...(cleanedStaleSwapLock ? { cleanedStaleSwapLock } : {}),
  };
}

export function capturePathDevInoSync(targetPath: string): { readonly dev: number; readonly ino: number } | null {
  try { const st = lstatSync(targetPath); return { dev: st.dev, ino: st.ino }; } catch { return null; }
}

export function isPathUnlinkedOrReplacedSync(
  targetPath: string,
  expected: { readonly dev: number; readonly ino: number } | null,
): boolean {
  if (expected === null) return false;
  try {
    const cur = lstatSync(targetPath);
    return cur.dev !== expected.dev || cur.ino !== expected.ino;
  } catch (e) {
    return (e as NodeJS.ErrnoException)?.code === "ENOENT";
  }
}
