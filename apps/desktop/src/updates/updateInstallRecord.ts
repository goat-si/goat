// Adapted from apps/desktop/src/updates/updateInstallRecord.ts:1-49 @ 916b5ccc1b2.
// GOAT 2 adds the awaiting-workspace phase of GOAT 1 #3992 (P1-04.3 item 3): startup no longer deletes the record of an
// update that applied. It marks it `awaiting-workspace` and keeps it until the workspace window confirms it mounted, so
// an update whose window stays blank leaves the record behind for diagnosis. Writes, removals and the confirmation run
// one at a time, and a confirmation removes only a record still awaiting this version, never the next install's.
import { lstat, readFile, rm } from "node:fs/promises";
import { join } from "node:path";
import type { DesktopUpdateReleaseNote } from "./releaseNotes.ts";
import type { AppliedDesktopUpdateInfo, ConfirmUpdateWorkspaceResult } from "./updateMachine.ts";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { SWAP_LOCK_FILENAME, withSwapLockMutex } from "./swapBootGuard.ts";
import { isWindowsHelperLockHeld, WINDOWS_HELPER_LOCK_FILENAME } from "./windowsUpdateInstaller.ts";
import { BLOCKED_UPDATE_VERSION_FILENAME } from "./updaterRollbackAndCancel.ts";
import { writeFileAtomic } from "./writeFileAtomic.ts";

export const DESKTOP_UPDATE_INSTALL_RECORD_FILE = "desktop-update-install.json";

export interface InstallRecord {
  fromVersion: string;
  targetVersion: string;
  phase?: "awaiting-workspace";
  stayClosed?: boolean;
  releaseNotes?: readonly DesktopUpdateReleaseNote[];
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
  /** undefined: no file; null: unreadable or not a record. */
  const read = async (): Promise<InstallRecord | null | undefined> => {
    let record: unknown;
    try { record = JSON.parse(await readFile(path, "utf8")); }
    catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
      if (!(error instanceof SyntaxError)) throw error;
      return null;
    }
    if (!record || typeof record !== "object") return null;
    const { fromVersion, targetVersion, phase, releaseNotes, stayClosed } = record as Partial<InstallRecord>;
    if (typeof fromVersion !== "string" || typeof targetVersion !== "string") return null;
    const notes = sanitizeReleaseNotes(releaseNotes);
    return {
      fromVersion,
      targetVersion,
      ...(stayClosed === true ? { stayClosed } : {}),
      ...(phase === "awaiting-workspace" ? { phase } : {}),
      ...(notes.length > 0 ? { releaseNotes: notes } : {}),
    };
  };
  // Install attempts write their record before handoff. Only boot confirmation can
  // clear it while a helper owns the target or an install on quit awaits its first mount.
  const change = (work: () => Promise<void>) => withSwapLockMutex(directory, Date.now, async () => {
    const locked = await lstat(join(directory, SWAP_LOCK_FILENAME)).catch((error: NodeJS.ErrnoException) => {
      if (error.code === "ENOENT") return null;
      throw error;
    });
    if (locked || (process.platform === "win32" && await isWindowsHelperLockHeld(join(directory, WINDOWS_HELPER_LOCK_FILENAME)))) {
      throw new UpdateDiagnostic("updateDiagnostic40");
    }
    const pending = await read();
    if (pending?.stayClosed && pending.targetVersion === appVersion) {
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
        if (record !== null && record.fromVersion === appVersion && record.targetVersion !== appVersion) return record.targetVersion;
        if (record !== null && record.targetVersion === appVersion && record.fromVersion !== appVersion) {
          if (record.phase !== "awaiting-workspace") {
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
        if (!record || record.phase !== "awaiting-workspace" || record.targetVersion !== appVersion) {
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
