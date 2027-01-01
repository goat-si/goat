// Adapted from apps/desktop/src/updates/updateInstallRecord.ts:1-49 @ 916b5ccc1b2.
// GOAT 2 adds the awaiting-workspace phase of GOAT 1 #3992 (P1-04.3 item 3): startup no longer deletes the record of an
// update that applied. It marks it `awaiting-workspace` and keeps it until the workspace window confirms it mounted, so
// an update whose window stays blank leaves the record behind for diagnosis. Writes, removals and the confirmation run
// one at a time, and a confirmation removes only a record still awaiting this version, never the next install's.
import { lstat, readFile, rm } from "node:fs/promises";
import { randomUUID } from "node:crypto";
import { basename, dirname, isAbsolute, join } from "node:path";
import type { DesktopUpdateReleaseNote } from "./releaseNotes.ts";
import type { AppliedDesktopUpdateInfo, ConfirmUpdateWorkspaceResult } from "./updateMachine.ts";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { acquireSwapLock, releaseSwapLock, updateSwapLockHelper, SWAP_LOCK_FILENAME, withSwapLockMutex } from "./swapBootGuard.ts";
import { isWindowsHelperLockHeld, WINDOWS_HELPER_LOCK_FILENAME } from "./windowsUpdateInstaller.ts";
import { BLOCKED_UPDATE_VERSION_FILENAME, INSTALL_RECORD_FILE } from "./updaterRollbackAndCancel.ts";
import { writeFileAtomic } from "./writeFileAtomic.ts";

export const DESKTOP_UPDATE_INSTALL_RECORD_FILE = INSTALL_RECORD_FILE;

export interface InstallRecord {
  fromVersion: string;
  targetVersion: string;
  phase?: "awaiting-workspace" | "verifying" | "rolled-back";
  rollbackPendingBlock?: boolean;
  stayClosed?: boolean;
  backupTag?: string;
  releaseNotes?: readonly DesktopUpdateReleaseNote[];
}

function isPendingRollbackBlock(record: InstallRecord | null | undefined): boolean {
  return record?.rollbackPendingBlock === true || record?.phase === "rolled-back";
}

export interface InstallRecordPort {
  readNotAppliedInstallVersion(): Promise<string | null>;
  writeInstallRecord(targetVersion: string, releaseNotes?: readonly DesktopUpdateReleaseNote[], stayClosed?: boolean): Promise<void>;
  removeInstallRecord(): Promise<void>;
  /** The updated workspace mounted: removes a record awaiting this version and returns applied update metadata. */
  confirmWorkspaceMounted(): Promise<ConfirmUpdateWorkspaceResult>;
}

function sanitizeReleaseNotes(raw: unknown): readonly DesktopUpdateReleaseNote[] {
  if (!Array.isArray(raw)) return [];
  const out: DesktopUpdateReleaseNote[] = [];
  for (const entry of raw) {
    if (typeof entry !== "object" || entry === null || Array.isArray(entry)) continue;
    const item = entry as Record<string, unknown>;
    if (
      typeof item["version"] !== "string" ||
      !Array.isArray(item["items"]) ||
      !item["items"].every((line) => typeof line === "string") ||
      typeof item["totalItems"] !== "number" ||
      !Number.isFinite(item["totalItems"]) ||
      item["totalItems"] < 0
    ) {
      continue;
    }
    out.push({
      version: item["version"],
      items: item["items"],
      totalItems: item["totalItems"],
      ...(typeof item["releasedAt"] === "string" ? { releasedAt: item["releasedAt"] } : {}),
      ...(typeof item["intro"] === "string" ? { intro: item["intro"] } : {}),
      ...(typeof item["stats"] === "string" ? { stats: item["stats"] } : {}),
    });
  }
  return out;
}

/** undefined: no file; null: unreadable or not a record. */
async function readInstallRecord(path: string): Promise<InstallRecord | null | undefined> {
  const info = await lstat(path).catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return null;
    throw error;
  });
  if (!info) return undefined;
  if (!info.isFile()) throw new UpdateDiagnostic("updateDiagnostic51");
  let record: unknown;
  try { record = JSON.parse(await readFile(path, "utf8")); }
  catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
    if (!(error instanceof SyntaxError)) throw error;
    return null;
  }
  if (!record || typeof record !== "object") return null;
  const { fromVersion, targetVersion, phase, releaseNotes, stayClosed, backupTag, rollbackPendingBlock } = record as Partial<InstallRecord>;
  if (typeof fromVersion !== "string" || typeof targetVersion !== "string") return null;
  const notes = sanitizeReleaseNotes(releaseNotes);
  return {
    fromVersion,
    targetVersion,
    ...(stayClosed === true ? { stayClosed } : {}),
    ...(typeof backupTag === "string" && /^[a-f0-9]{12}$/u.test(backupTag) ? { backupTag } : {}),
    ...(phase === "awaiting-workspace" || phase === "verifying" || phase === "rolled-back" ? { phase } : {}),
    ...(rollbackPendingBlock === true ? { rollbackPendingBlock } : {}),
    ...(notes.length > 0 ? { releaseNotes: notes } : {}),
  };
}

/** Runs once after winning the singleton lock, before starting the host or workspace. */
export async function verifyInstallOnQuit(
  userData: string, version: string, execPath: string, env: NodeJS.ProcessEnv, pid: number,
): Promise<"proceed" | "exit"> {
  const directory = join(userData, "updates");
  const path = join(directory, INSTALL_RECORD_FILE);
  const record = await readInstallRecord(path);
  if (!record?.stayClosed || record.targetVersion !== version || record.fromVersion === version) return "proceed";
  const { resolveMacAppBundlePath } = await import("./detectUpdateEnvironment.ts");
  const platform = process.platform;
  const image = platform === "linux" && env["APPIMAGE"] ? env["APPIMAGE"] : undefined;
  const target = platform === "darwin" ? resolveMacAppBundlePath(execPath) :
    image ?? (platform === "win32" || /^goat2-desktop(-nightly)?$/u.test(basename(execPath)) ? dirname(execPath) : null);
  if (!target || !isAbsolute(target)) return "proceed";
  const targetInfo = await lstat(target).catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return null;
    throw error;
  });
  if (!targetInfo) return "proceed";
  if (image ? !targetInfo.isFile() : !targetInfo.isDirectory()) throw new UpdateDiagnostic("updateDiagnostic51");
  const kept = platform === "linux" && !image && record.backupTag;
  const backup = kept ? target + ".previous-" + kept : target + ".rollback";
  const info = await lstat(backup).catch((error: NodeJS.ErrnoException) => {
    if (error.code === "ENOENT") return null;
    throw error;
  });
  if (!info) return "proceed";
  if (image ? !info.isFile() : !info.isDirectory()) throw new UpdateDiagnostic("updateDiagnostic51");
  if (!record.phase) {
    await writeFileAtomic(path, JSON.stringify({ ...record, phase: "verifying" }), { mode: 0o600 });
    return "proceed";
  }
  await writeFileAtomic(path, JSON.stringify({ ...record, rollbackPendingBlock: true }), { mode: 0o600 });
  const { createNodeInPlaceUpdateDeps } = await import("./applyVerifiedUpdate.ts");
  const { helperEnvironment, SWAP_HELPER_SCRIPT, relaunchIdentityArgs, relaunchCaArgs } = await import("./swapHelperScript.ts");
  const deps = createNodeInPlaceUpdateDeps();
  const clean = helperEnvironment(env);
  if (platform === "win32") {
    const { startWindowsUpdateInstall } = await import("./windowsUpdateInstaller.ts");
    await startWindowsUpdateInstall({
      rollbackOnly: true, processId: pid, updatesDir: directory, execPath, env: clean, relaunchDataDir: dirname(userData),
    }, deps);
    return "exit";
  }
  const { resolveBundledSwapBin } = await import("./prepareInPlaceUpdate.ts");
  const mac = platform === "darwin";
  const backupExec = mac ? join(backup, "Contents", "MacOS", basename(execPath)) : join(backup, basename(execPath));
  const swapBin = (await resolveBundledSwapBin(platform, backupExec, backup, deps))
    ?? (await resolveBundledSwapBin(platform, execPath, target, deps));
  const wrapper = !mac && !image && await lstat(join(backup, basename(execPath) + ".sh"))
    .then((st) => st.isFile() && (st.mode & 0o100) !== 0, () => false);
  const relaunch = mac ? target : image ?? (wrapper ? execPath + ".sh" : execPath);
  const generation = randomUUID();
  const now = Date.now();
  const lock = await acquireSwapLock(directory, {
    generation, oldPid: pid, helperPid: null, targetPath: target, targetVersion: record.fromVersion,
    createdAtMs: now, deadlineMs: now + 120_000,
  });
  try {
    const helperPid = await deps.spawnDetached("/bin/sh", [
      "-c", SWAP_HELPER_SCRIPT, "goat2-rollback", String(pid), target, "", "", backup, "", join(directory, "install-helper.log"),
      mac ? "open" : "exec", relaunch, "60", kept ? "keep" : "delete", "rollback", "", "", lock, generation, "", swapBin ?? "",
      userData, env["APPDIR"] ?? "", "", "", relaunch, ...relaunchIdentityArgs(dirname(userData), env["GOAT2_HOST_PORT"]),
      ...relaunchCaArgs(env),
    ], clean);
    if (!helperPid) throw new UpdateDiagnostic("updateDiagnostic40");
    await updateSwapLockHelper(directory, generation, helperPid);
  } catch (error) {
    await releaseSwapLock(directory, generation);
    throw error;
  }
  return "exit";
}

export function makeUpdateInstallRecord(directory: string, appVersion: string): InstallRecordPort {
  const path = join(directory, DESKTOP_UPDATE_INSTALL_RECORD_FILE);
  let bootObserved = false;
  let queue: Promise<unknown> = Promise.resolve();
  const serial = <T>(work: () => Promise<T>): Promise<T> => {
    const run = queue.then(work, work);
    queue = run.catch(() => undefined);
    return run;
  };
  const writeAtomic = async (body: string) => {
    await writeFileAtomic(path, body, { mode: 0o600 });
  };
  const remove = async () => { await rm(path, { force: true }); };
  const read = () => readInstallRecord(path);
  // Install attempts write their record before handoff. Only boot confirmation can
  // clear it while a helper owns the target or an install on quit awaits its first mount.
  const change = (work: () => Promise<void>, recoverVersion?: string) => withSwapLockMutex(directory, Date.now, async () => {
    const locked = await lstat(join(directory, SWAP_LOCK_FILENAME)).catch((error: NodeJS.ErrnoException) => {
      if (error.code === "ENOENT") return null;
      throw error;
    });
    if (locked || (process.platform === "win32" && await isWindowsHelperLockHeld(join(directory, WINDOWS_HELPER_LOCK_FILENAME)))) {
      throw new UpdateDiagnostic("updateDiagnostic40");
    }
    const pending = await read();
    if (recoverVersion !== undefined) {
      if (!pending || !isPendingRollbackBlock(pending) || pending.targetVersion !== recoverVersion) return;
      await writeFileAtomic(join(directory, BLOCKED_UPDATE_VERSION_FILENAME), JSON.stringify({
        version: recoverVersion, rolledBackAt: new Date().toISOString(),
      }));
    } else if (pending === null || isPendingRollbackBlock(pending) || (pending?.stayClosed && pending.targetVersion === appVersion)) {
      throw new UpdateDiagnostic("updateDiagnostic40");
    }
    await work();
  });
  return {
    writeInstallRecord: (targetVersion, releaseNotes, stayClosed) =>
      serial(() => change(async () => {
        const notes = sanitizeReleaseNotes(releaseNotes);
        const payload: InstallRecord = {
          fromVersion: appVersion,
          ...(stayClosed ? { stayClosed } : {}),
          targetVersion,
          ...(notes.length > 0 ? { releaseNotes: notes } : {}),
        };
        await writeAtomic(JSON.stringify(payload));
      })),
    removeInstallRecord: () => serial(() => change(remove)),
    readNotAppliedInstallVersion: () =>
      serial(async () => {
        const record = await read();
        if (record === undefined) return null;
        if (record && isPendingRollbackBlock(record) && record.targetVersion !== appVersion) {
          await change(remove, record.targetVersion);
          return record.targetVersion;
        }
        if (record !== null && record.fromVersion === appVersion && record.targetVersion !== appVersion) return record.targetVersion;
        if (record !== null && record.targetVersion === appVersion && record.fromVersion !== appVersion) {
          if (record.phase === "rolled-back") {
            await writeFileAtomic(join(directory, BLOCKED_UPDATE_VERSION_FILENAME), JSON.stringify({
              version: appVersion, failedBootAt: new Date().toISOString(),
            }));
          } else if (record.phase !== "awaiting-workspace") {
            await writeAtomic(JSON.stringify({ ...record, phase: "awaiting-workspace" }));
          } else if (!bootObserved) {
            await writeFileAtomic(join(directory, BLOCKED_UPDATE_VERSION_FILENAME), JSON.stringify({
              version: appVersion, failedBootAt: new Date().toISOString(),
            }));
          }
          bootObserved = true;
          return null;
        }
        await change(remove);
        return null;
      }),
    confirmWorkspaceMounted: () =>
      serial(async (): Promise<ConfirmUpdateWorkspaceResult> => {
        const record = await read();
        if (
          !record?.phase ||
          record.phase === "rolled-back" ||
          record.targetVersion !== appVersion ||
          (record.stayClosed && record.rollbackPendingBlock)
        ) {
          return { confirmed: false };
        }
        await remove();
        const appliedUpdate: AppliedDesktopUpdateInfo = {
          fromVersion: record.fromVersion,
          targetVersion: record.targetVersion,
          releaseNotes: record.releaseNotes ?? [],
        };
        return { confirmed: true, appliedUpdate };
      }),
  };
}
