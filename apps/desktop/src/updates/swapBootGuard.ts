import { link, lstat, mkdir, open, readFile, rename, rm } from "node:fs/promises";
import { join } from "node:path";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import {
  parseSwapLockRecord,
  SWAP_LOCK_FILENAME,
  SWAP_LOCK_NO_HELPER_GRACE_MS,
  SWAP_LOCK_POLL_MS,
  SWAP_LOCK_TTL_MS,
  SWAP_LOCK_WAIT_TIMEOUT_MS,
  type BootGuardDeps,
  type BootGuardResult,
  type SwapLockRecord,
} from "./swapBootGuardBoot.ts";

export {
  capturePathDevInoSync,
  cleanStalePosixSingletonLockSync,
  guardBootDuringActiveSwapSync,
  isPathUnlinkedOrReplacedSync,
  parseSwapLockRecord,
  SWAP_LOCK_FILENAME,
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

async function writeTempLockFile(tmpPath: string, body: string): Promise<void> {
  const handle = await open(tmpPath, "wx", 0o600);
  try {
    await handle.writeFile(body, "utf8");
    await handle.datasync();
  } finally {
    await handle.close();
  }
}

/**
 * Exclusive atomic lock acquisition: writes full JSON to a private temp file, fsyncs, and
 * atomically hard-links it to `swap.lock` (`link(2)` fails with EEXIST if present and NEVER
 * exposes an empty or truncated `swap.lock`). Recovers at most once from a provably stale lock
 * using compare-and-remove by generation + (dev, ino).
 */
export async function acquireSwapLock(
  updatesDir: string,
  record: SwapLockRecord,
  deps: Pick<BootGuardDeps, "now" | "isPidAlive"> = {},
): Promise<string> {
  await mkdir(updatesDir, { recursive: true, mode: 0o700 });
  const lockPath = join(updatesDir, SWAP_LOCK_FILENAME);
  const body = JSON.stringify(record) + "\n";
  const now = deps.now ?? Date.now;
  const isPidAlive = deps.isPidAlive ?? defaultIsPidAlive;

  for (let attempt = 0; attempt < 2; attempt += 1) {
    const tmpPath = join(updatesDir, `.${SWAP_LOCK_FILENAME}.tmp.${process.pid}.${record.generation}.${attempt}`);
    try {
      await writeTempLockFile(tmpPath, body);
      try {
        await link(tmpPath, lockPath);
        return lockPath;
      } finally {
        await rm(tmpPath, { force: true }).catch(() => undefined);
      }
    } catch (error) {
      if ((error as NodeJS.ErrnoException)?.code !== "EEXIST") throw error;
      const st = await lstat(lockPath).catch(() => null);
      const existing = await readSwapLock(updatesDir);
      if (existing !== null) {
        if (!isSwapLockStale(existing, now(), isPidAlive)) {
          throw Object.assign(new UpdateDiagnostic("updateDiagnostic77", { v1: "another update swap is already in progress" }), { code: "EEXIST" });
        }
        if (attempt === 0) {
          const again = await readSwapLock(updatesDir);
          const stAgain = await lstat(lockPath).catch(() => null);
          if (again !== null && again.generation === existing.generation && st !== null && stAgain !== null && stAgain.ino === st.ino) {
            await rm(lockPath, { force: true }).catch(() => undefined);
          }
        }
      } else {
        // Never unlink an unreadable/corrupt lock immediately unless it persisted beyond the grace window.
        if (st === null || now() - st.mtimeMs <= SWAP_LOCK_NO_HELPER_GRACE_MS) {
          throw Object.assign(new UpdateDiagnostic("updateDiagnostic77", { v1: "another update swap is already in progress" }), { code: "EEXIST" });
        }
        if (attempt === 0) {
          await rm(lockPath, { force: true }).catch(() => undefined);
        }
      }
    }
  }
  throw Object.assign(new UpdateDiagnostic("updateDiagnostic77", { v1: "another update swap is already in progress" }), { code: "EEXIST" });
}

/** Atomically replaces swap.lock with helperPid strictly while generation still matches (temp-file + rename). */
export async function updateSwapLockHelper(
  updatesDir: string,
  generation: string,
  helperPid: number,
  helperStartId?: string,
): Promise<boolean> {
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
    const again = await readSwapLock(updatesDir);
    if (again === null || again.generation !== generation) {
      await rm(tmpPath, { force: true }).catch(() => undefined);
      return false;
    }
    await rename(tmpPath, lockPath);
    return true;
  } catch {
    await rm(tmpPath, { force: true }).catch(() => undefined);
    return false;
  }
}

/** Compare-and-remove swap.lock strictly if its generation (and inode) still match `generation`. */
export async function releaseSwapLock(updatesDir: string, generation: string): Promise<boolean> {
  const lockPath = join(updatesDir, SWAP_LOCK_FILENAME);
  const stBefore = await lstat(lockPath).catch(() => null);
  const existing = await readSwapLock(updatesDir);
  if (existing === null || existing.generation !== generation || stBefore === null) return false;
  const stAfter = await lstat(lockPath).catch(() => null);
  if (stAfter === null || stAfter.dev !== stBefore.dev || stAfter.ino !== stBefore.ino) return false;
  await rm(lockPath, { force: true });
  return true;
}
