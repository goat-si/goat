import { mkdir, open, readFile, rm, writeFile } from "node:fs/promises";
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

/**
 * Exclusive lock acquisition using O_CREAT | O_EXCL (`"wx"`).
 * Recovers at most once from a provably stale lock using compare-and-remove by generation.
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
    try {
      const handle = await open(lockPath, "wx", 0o600);
      try {
        await handle.writeFile(body, "utf8");
      } finally {
        await handle.close();
      }
      return lockPath;
    } catch (error) {
      if ((error as NodeJS.ErrnoException)?.code !== "EEXIST") throw error;
      const existing = await readSwapLock(updatesDir);
      if (existing !== null && !isSwapLockStale(existing, now(), isPidAlive)) {
        throw Object.assign(new UpdateDiagnostic("updateDiagnostic77", { v1: "another update swap is already in progress" }), { code: "EEXIST" });
      }
      if (attempt === 0) {
        if (existing !== null) {
          const again = await readSwapLock(updatesDir);
          if (again !== null && again.generation === existing.generation) {
            await rm(lockPath, { force: true }).catch(() => undefined);
          }
        } else {
          await rm(lockPath, { force: true }).catch(() => undefined);
        }
      }
    }
  }
  throw Object.assign(new UpdateDiagnostic("updateDiagnostic77", { v1: "another update swap is already in progress" }), { code: "EEXIST" });
}

/** Updates helperPid in swap.lock strictly while generation still matches. */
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
  await writeFile(join(updatesDir, SWAP_LOCK_FILENAME), JSON.stringify(updated) + "\n", { mode: 0o600 });
  return true;
}

/** Compare-and-remove swap.lock strictly if its generation matches `generation`. */
export async function releaseSwapLock(updatesDir: string, generation: string): Promise<boolean> {
  const existing = await readSwapLock(updatesDir);
  if (existing === null || existing.generation !== generation) return false;
  await rm(join(updatesDir, SWAP_LOCK_FILENAME), { force: true });
  return true;
}
