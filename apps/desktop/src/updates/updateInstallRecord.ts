// Adapted from apps/desktop/src/updates/updateInstallRecord.ts:1-49 @ 916b5ccc1b2.
// GOAT 2 adds the awaiting-workspace phase of GOAT 1 #3992 (P1-04.3 item 3): startup no longer deletes the record of an
// update that applied. It marks it `awaiting-workspace` and keeps it until the workspace window confirms it mounted, so
// an update whose window stays blank leaves the record behind for diagnosis. Writes, removals and the confirmation run
// one at a time, and a confirmation removes only a record still awaiting this version, never the next install's.
import { randomUUID } from "node:crypto";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { DesktopUpdateReleaseNote } from "./releaseNotes.ts";
import type { AppliedDesktopUpdateInfo, ConfirmUpdateWorkspaceResult } from "./updateMachine.ts";

export const DESKTOP_UPDATE_INSTALL_RECORD_FILE = "desktop-update-install.json";

export interface InstallRecord {
  fromVersion: string;
  targetVersion: string;
  phase?: "awaiting-workspace";
  releaseNotes?: readonly DesktopUpdateReleaseNote[];
}

export interface InstallRecordPort {
  readNotAppliedInstallVersion(): Promise<string | null>;
  writeInstallRecord(targetVersion: string, releaseNotes?: readonly DesktopUpdateReleaseNote[]): Promise<void>;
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
  let queue: Promise<unknown> = Promise.resolve();
  const serial = <T>(work: () => Promise<T>): Promise<T> => {
    const run = queue.then(work, work);
    queue = run.catch(() => undefined);
    return run;
  };
  const writeAtomic = async (body: string) => {
    await mkdir(directory, { recursive: true });
    const tmp = join(directory, `.${DESKTOP_UPDATE_INSTALL_RECORD_FILE}.${process.pid}.${randomUUID()}.tmp`);
    try {
      await writeFile(tmp, body, { encoding: "utf8", mode: 0o600 });
      await rename(tmp, path);
    } catch (error) {
      await rm(tmp, { force: true }).catch(() => undefined);
      throw error;
    }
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
    const { fromVersion, targetVersion, phase, releaseNotes } = record as Partial<InstallRecord>;
    if (typeof fromVersion !== "string" || typeof targetVersion !== "string") return null;
    const notes = sanitizeReleaseNotes(releaseNotes);
    return {
      fromVersion,
      targetVersion,
      ...(phase === "awaiting-workspace" ? { phase } : {}),
      ...(notes.length > 0 ? { releaseNotes: notes } : {}),
    };
  };
  return {
    writeInstallRecord: (targetVersion, releaseNotes) =>
      serial(async () => {
        const notes = sanitizeReleaseNotes(releaseNotes);
        const payload: InstallRecord = {
          fromVersion: appVersion,
          targetVersion,
          ...(notes.length > 0 ? { releaseNotes: notes } : {}),
        };
        await writeAtomic(JSON.stringify(payload));
      }),
    removeInstallRecord: () => serial(remove),
    readNotAppliedInstallVersion: () =>
      serial(async () => {
        const record = await read();
        if (record === undefined) return null;
        if (record !== null && record.fromVersion === appVersion && record.targetVersion !== appVersion) return record.targetVersion;
        if (record !== null && record.targetVersion === appVersion && record.fromVersion !== appVersion) {
          if (record.phase !== "awaiting-workspace") {
            await writeAtomic(JSON.stringify({ ...record, phase: "awaiting-workspace" }));
          }
          return null;
        }
        await remove();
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
