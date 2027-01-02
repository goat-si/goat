import { lstat, mkdir, open, readFile, rename, rm, rmdir } from "node:fs/promises";
import { join } from "node:path";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import {
  parseSwapLockRecord,
  SWAP_LOCK_FILENAME,
  SWAP_LOCK_MUTEX_STALE_MS,
  SWAP_LOCK_MUTEX_SUFFIX,
  SWAP_LOCK_NO_HELPER_GRACE_MS,
  type BootGuardDeps,
  type SwapLockRecord,
} from "./swapBootGuardBoot.ts";

export {
  capturePathDevInoSync,
  cleanStalePosixSingletonLockSync,
  guardBootDuringActiveSwapSync,
  isPathUnlinkedOrReplacedSync,
  parseSwapLockRecord,
  SWAP_LOCK_FILENAME,
  SWAP_LOCK_MUTEX_STALE_MS,
  SWAP_LOCK_MUTEX_SUFFIX,
  SWAP_LOCK_NO_HELPER_GRACE_MS,
  SWAP_LOCK_POLL_MS,
  SWAP_LOCK_TTL_MS,
  SWAP_LOCK_WAIT_TIMEOUT_MS,
  type BootGuardDeps,
  type BootGuardResult,
  type SwapLockRecord,
} from "./swapBootGuardBoot.ts";

function defaultIsPidAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException)?.code === "EPERM";
  }
}

function isSwapLockStale(record: SwapLockRecord, nowMs: number, isPidAlive: (pid: number) => boolean): boolean {
  if (nowMs >= record.deadlineMs) return true;
  if (record.helperPid !== null) return !isPidAlive(record.helperPid);
  return !isPidAlive(record.oldPid) && nowMs - record.createdAtMs > SWAP_LOCK_NO_HELPER_GRACE_MS;
}

export async function readSwapLock(updatesDir: string): Promise<SwapLockRecord | null> {
  const lockPath = join(updatesDir, SWAP_LOCK_FILENAME);
  try {
    return parseSwapLockRecord(JSON.parse(await readFile(lockPath, "utf8")));
  } catch {
    return null;
  }
}

/**
 * Checks whether an active (non-stale) `swap.lock` is held. Must be called under `withSwapLockMutex`.
 * Clears a provably stale `swap.lock` (expired deadline or dead helper PID) so a crashed updater
 * helper never wedges future updates in a running session.
 */
export async function hasActiveSwapLockLocked(
  updatesDir: string,
  deps: Pick<BootGuardDeps, "now" | "isPidAlive"> = {},
): Promise<boolean> {
  const now = deps.now ?? Date.now;
  const isPidAlive = deps.isPidAlive ?? defaultIsPidAlive;
  const lockPath = join(updatesDir, SWAP_LOCK_FILENAME);
  const st = await lstat(lockPath).catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return null;
    throw error;
  });
  if (st === null) return false;
  const existing = await readSwapLock(updatesDir);
  if (existing !== null) {
    if (!isSwapLockStale(existing, now(), isPidAlive)) return true;
  } else if (now() - st.mtimeMs <= SWAP_LOCK_NO_HELPER_GRACE_MS) {
    return true;
  }
  await rm(lockPath, { force: true }).catch(() => undefined);
  return false;
}

async function writeTempLockFile(tmpPath: string, body: string): Promise<void> {
  const handle = await open(tmpPath, "wx", 0o600);
  try {
    await handle.writeFile(body, "utf8");
    await handle.datasync();
  } finally {
    await handle.close();
  }
}

function busySwapLockError(): Error {
  return Object.assign(
    new UpdateDiagnostic("updateDiagnostic77", { v1: "another update swap is already in progress" }),
    { code: "EEXIST" },
  );
}

/**
 * Kernel-atomic POSIX `mkdir` mutex (`updates/swap.lock.mu`) serializing EVERY read-check-mutate
 * and read-check-unlink transition on `swap.lock` across Node/Electron and `/bin/sh` helpers.
 * Guarantees an older generation owner can never overwrite or unlink a newer generation's lock.
 */
export async function withSwapLockMutex<T>(
  updatesDir: string,
  now: () => number,
  fn: () => Promise<T>,
): Promise<T> {
  await mkdir(updatesDir, { recursive: true, mode: 0o700 });
  const muPath = join(updatesDir, `${SWAP_LOCK_FILENAME}${SWAP_LOCK_MUTEX_SUFFIX}`);
  const deadline = now() + 3_000;
  let acquired = false;
  while (now() <= deadline) {
    try {
      await mkdir(muPath, { mode: 0o700 });
      acquired = true;
      break;
    } catch (error) {
      if ((error as NodeJS.ErrnoException)?.code !== "EEXIST") throw error;
      const st = await lstat(muPath).catch(() => null);
      if (st !== null && now() - st.mtimeMs > SWAP_LOCK_MUTEX_STALE_MS) {
        await rmdir(muPath).catch(() => undefined);
        continue;
      }
      await new Promise((resolve) => setTimeout(resolve, 15));
    }
  }
  if (!acquired) throw busySwapLockError();
  try {
    return await fn();
  } finally {
    await rmdir(muPath).catch(() => undefined);
  }
}

/**
 * Exclusive atomic lock acquisition serialized under `swap.lock.mu`:
 * writes full JSON to a private temp file, `datasync()`s, and atomically replaces `swap.lock`
 * only when absent or provably stale (never exposes an empty/truncated `swap.lock`).
 */
export async function acquireSwapLock(
  updatesDir: string,
  record: SwapLockRecord,
  deps: Pick<BootGuardDeps, "now" | "isPidAlive"> = {},
): Promise<string> {
  const now = deps.now ?? Date.now;
  const isPidAlive = deps.isPidAlive ?? defaultIsPidAlive;
  const lockPath = join(updatesDir, SWAP_LOCK_FILENAME);
  const body = JSON.stringify(record) + "\n";

  return withSwapLockMutex(updatesDir, now, async () => {
    const st = await lstat(lockPath).catch(() => null);
    if (st !== null) {
      const existing = await readSwapLock(updatesDir);
      if (existing !== null) {
        if (!isSwapLockStale(existing, now(), isPidAlive)) {
          throw busySwapLockError();
        }
      } else if (now() - st.mtimeMs <= SWAP_LOCK_NO_HELPER_GRACE_MS) {
        // Never unlink an unreadable/corrupt lock before the grace window expires.
        throw busySwapLockError();
      }
    }
    const tmpPath = join(updatesDir, `.${SWAP_LOCK_FILENAME}.tmp.${process.pid}.${record.generation}`);
    try {
      await writeTempLockFile(tmpPath, body);
      await rename(tmpPath, lockPath);
      return lockPath;
    } catch (error) {
      await rm(tmpPath, { force: true }).catch(() => undefined);
      throw error;
    }
  });
}

/** Atomically replaces `swap.lock` with `helperPid` strictly while generation matches under `swap.lock.mu`. */
export async function updateSwapLockHelper(
  updatesDir: string,
  generation: string,
  helperPid: number,
  helperStartId?: string,
): Promise<boolean> {
  try {
    return await withSwapLockMutex(updatesDir, Date.now, async () => {
      const existing = await readSwapLock(updatesDir);
      if (existing === null || existing.generation !== generation) return false;
      const updated: SwapLockRecord = {
        ...existing,
        helperPid,
        ...(helperStartId !== undefined ? { helperStartId } : {}),
      };
      const lockPath = join(updatesDir, SWAP_LOCK_FILENAME);
      const tmpPath = join(updatesDir, `.${SWAP_LOCK_FILENAME}.upd.${process.pid}.${generation}`);
      try {
        await writeTempLockFile(tmpPath, JSON.stringify(updated) + "\n");
        await rename(tmpPath, lockPath);
        return true;
      } catch {
        await rm(tmpPath, { force: true }).catch(() => undefined);
        return false;
      }
    });
  } catch {
    return false;
  }
}

/** Atomically compare-and-remove `swap.lock` strictly if generation matches under `swap.lock.mu`. */
export async function releaseSwapLock(updatesDir: string, generation: string): Promise<boolean> {
  try {
    return await withSwapLockMutex(updatesDir, Date.now, async () => {
      const existing = await readSwapLock(updatesDir);
      if (existing === null || existing.generation !== generation) return false;
      await rm(join(updatesDir, SWAP_LOCK_FILENAME), { force: true });
      return true;
    });
  } catch {
    return false;
  }
}
