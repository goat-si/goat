// Adapted from apps/desktop/src/updates/updateInstallRecord.ts:1-49 @ 916b5ccc1b2.
// GOAT 2 adds the awaiting-workspace phase of GOAT 1 #3992 (P1-04.3 item 3): startup no longer deletes the record of an
// update that applied. It marks it `awaiting-workspace` and keeps it until the workspace window confirms it mounted, so
// an update whose window stays blank leaves the record behind for diagnosis. Writes, removals and the confirmation run
// one at a time, and a confirmation removes only a record still awaiting this version, never the next install's.
import { readFile, writeFile, rm } from "node:fs/promises";
import { join } from "node:path";
export const DESKTOP_UPDATE_INSTALL_RECORD_FILE = "desktop-update-install.json";
export interface InstallRecord { fromVersion: string; targetVersion: string; phase?: "awaiting-workspace" }
export interface InstallRecordPort {
  readNotAppliedInstallVersion(): Promise<string | null>;
  writeInstallRecord(targetVersion: string): Promise<void>;
  removeInstallRecord(): Promise<void>;
  /** The updated workspace mounted: removes a record awaiting this version. True when one was removed. */
  confirmWorkspaceMounted(): Promise<boolean>;
}
export function makeUpdateInstallRecord(directory: string, appVersion: string): InstallRecordPort {
  const path = join(directory, DESKTOP_UPDATE_INSTALL_RECORD_FILE);
  let queue: Promise<unknown> = Promise.resolve();
  const serial = <T>(work: () => Promise<T>): Promise<T> => {
    const run = queue.then(work, work);
    queue = run.catch(() => undefined);
    return run;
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
    const { fromVersion, targetVersion, phase } = record as Partial<InstallRecord>;
    if (typeof fromVersion !== "string" || typeof targetVersion !== "string") return null;
    return phase === "awaiting-workspace" ? { fromVersion, targetVersion, phase } : { fromVersion, targetVersion };
  };
  return {
    writeInstallRecord: (targetVersion) =>
      serial(async () => { await writeFile(path, JSON.stringify({ fromVersion: appVersion, targetVersion })); }),
    removeInstallRecord: () => serial(remove),
    readNotAppliedInstallVersion: () =>
      serial(async () => {
        const record = await read();
        if (record === undefined) return null;
        if (record !== null && record.fromVersion === appVersion && record.targetVersion !== appVersion) return record.targetVersion;
        if (record !== null && record.targetVersion === appVersion && record.fromVersion !== appVersion) {
          if (record.phase !== "awaiting-workspace") {
            await writeFile(path, JSON.stringify({ ...record, phase: "awaiting-workspace" }));
          }
          return null;
        }
        await remove();
        return null;
      }),
    confirmWorkspaceMounted: () =>
      serial(async () => {
        const record = await read();
        if (!record || record.phase !== "awaiting-workspace" || record.targetVersion !== appVersion) return false;
        await remove();
        return true;
      }),
  };
}
