// Adapted from apps/desktop/src/updates/updateInstallRecord.ts:1-49 @ 916b5ccc1b2.
import { readFile, writeFile, rm } from "node:fs/promises";
import { join } from "node:path";
export const DESKTOP_UPDATE_INSTALL_RECORD_FILE = "desktop-update-install.json";
export interface InstallRecord { fromVersion: string; targetVersion: string }
export interface InstallRecordPort {
  readNotAppliedInstallVersion(): Promise<string | null>;
  writeInstallRecord(targetVersion: string): Promise<void>;
  removeInstallRecord(): Promise<void>;
}
export function makeUpdateInstallRecord(directory: string, appVersion: string): InstallRecordPort {
  const path = join(directory, DESKTOP_UPDATE_INSTALL_RECORD_FILE);
  const removeInstallRecord = async () => { await rm(path, { force: true }); };
  return {
    async writeInstallRecord(targetVersion) { await writeFile(path, JSON.stringify({ fromVersion: appVersion, targetVersion })); },
    removeInstallRecord,
    async readNotAppliedInstallVersion() {
      let record: unknown;
      try { record = JSON.parse(await readFile(path, "utf8")); }
      catch (error) {
        if ((error as NodeJS.ErrnoException).code === "ENOENT") return null;
        if (!(error instanceof SyntaxError)) throw error;
      }
      if (record && typeof record === "object") {
        const { fromVersion, targetVersion } = record as Partial<InstallRecord>;
        if (typeof fromVersion === "string" && typeof targetVersion === "string" && fromVersion === appVersion && targetVersion !== appVersion) return targetVersion;
      }
      await removeInstallRecord(); return null;
    },
  };
}
