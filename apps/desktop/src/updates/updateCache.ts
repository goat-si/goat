import { lstat, readdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";

/**
 * The update cache holds one artifact: the one downloading, waiting to install, or handed to a waiting helper.
 * Finished downloads are never reused after a restart (a restored offer downloads again), so every other artifact is
 * dead weight (5 releases, 1.8 GB on one Mac). Partial downloads (".<name>.<key>.part" and its ".meta.json") resume
 * the same offer after a restart, so the startup prune keeps the recent ones.
 */
export const PARTIAL_DOWNLOAD_KEEP_MS = 2 * 24 * 60 * 60 * 1000;

const PARTIAL_DOWNLOAD_RE = /^\..+\.part(?:\.meta\.json)?$/u;

export async function pruneUpdateCache(input: {
  readonly cacheDir: string;
  /** Files that stay whatever they are. */
  readonly keep: readonly (string | null | undefined)[];
  /** Partial downloads younger than this stay; 0 removes every partial. */
  readonly partialMaxAgeMs: number;
  readonly now: number;
  /** Asked before each removal: false stops the prune (a download started meanwhile). */
  readonly mayContinue: () => boolean;
}): Promise<string[]> {
  const cacheDir = resolve(input.cacheDir);
  const keep = new Set(input.keep.filter((path): path is string => typeof path === "string").map((path) => resolve(path)));
  let names: string[];
  try {
    names = await readdir(cacheDir);
  } catch {
    return [];
  }
  const removed: string[] = [];
  for (const name of names) {
    const full = join(cacheDir, name);
    if (keep.has(full)) continue;
    const partial = PARTIAL_DOWNLOAD_RE.test(name);
    // Other dot files (.metadata_never_index, .DS_Store) are not downloads.
    if (name.startsWith(".") && !partial) continue;
    const info = await lstat(full).catch(() => null);
    if (info === null || info.isDirectory()) continue;
    if (partial && input.now - info.mtimeMs < input.partialMaxAgeMs) continue;
    if (!input.mayContinue()) break;
    await rm(full, { force: true }).then(
      () => removed.push(name),
      () => undefined,
    );
  }
  return removed;
}

/** Records an artifact an installer may still read after this app exits (Windows setup.exe, an OS-opened installer). */
export const HANDED_OFF_UPDATE_FILE = "handed-off-update.json";
/** How long a handed-off artifact without a helper pid to watch stays protected. */
export const HANDOFF_WITHOUT_PID_KEEP_MS = 24 * 60 * 60 * 1000;

interface HandoffRecord {
  readonly file: string;
  readonly helperPid: number | null;
  readonly at: number;
}

/**
 * Written right after a handoff whose installer reads the cached artifact after this process is gone. A GOAT started
 * while that helper still waits (for the old app, its host or another process in the install folder) never saw the
 * handoff in memory; this record keeps its prunes away from the file.
 */
export async function writeHandoffRecord(updatesDir: string, record: HandoffRecord): Promise<void> {
  const target = join(updatesDir, HANDED_OFF_UPDATE_FILE);
  const temp = target + "." + String(process.pid) + ".tmp";
  await writeFile(temp, JSON.stringify(record) + "\n", { mode: 0o600 });
  await rename(temp, target);
}

function helperAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

/** The handed-off artifact while its helper may still need it; a record past that is removed. */
export async function liveHandoffArtifact(updatesDir: string, now: number): Promise<string | null> {
  const path = join(updatesDir, HANDED_OFF_UPDATE_FILE);
  let record: Partial<HandoffRecord>;
  try {
    record = JSON.parse(await readFile(path, "utf8")) as Partial<HandoffRecord>;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return null;
    await rm(path, { force: true }).catch(() => undefined);
    return null;
  }
  const pid = typeof record.helperPid === "number" && Number.isSafeInteger(record.helperPid) && record.helperPid > 0 ? record.helperPid : null;
  const at = typeof record.at === "number" ? record.at : 0;
  const live = pid !== null ? helperAlive(pid) : now - at < HANDOFF_WITHOUT_PID_KEEP_MS;
  if (live && typeof record.file === "string" && record.file.length > 0) return record.file;
  await rm(path, { force: true }).catch(() => undefined);
  return null;
}
