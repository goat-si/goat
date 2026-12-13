import { lstat, readdir, readFile, rm } from "node:fs/promises";
import { join, resolve } from "node:path";
import { renameWithTransientRetry, writeFileAtomic } from "./writeFileAtomic.ts";

export { renameWithTransientRetry };

/**
 * The update cache holds one artifact: the one downloading, waiting to install, or handed to a waiting helper.
 * Finished downloads are never reused after a restart (a restored offer downloads again), so every other artifact is
 * dead weight (5 releases, 1.8 GB on one Mac). Partial downloads (".<name>.<key>.part" and its ".meta.json") resume
 * the same offer after a restart, so the startup prune keeps the recent ones.
 */
export const PARTIAL_DOWNLOAD_KEEP_MS = 2 * 24 * 60 * 60 * 1000;

const PARTIAL_DOWNLOAD_RE = /^\..+\.part(?:\.meta\.json)?$/u;

/** How the cache compares paths: Windows file names ignore case, so "C:\Users\Jane" and "c:\users\jane" are one file. */
export function cachePathKey(path: string, platform: NodeJS.Platform = process.platform): string {
  const full = resolve(path);
  return platform === "win32" ? full.toLowerCase() : full;
}

export async function pruneUpdateCache(input: {
  readonly cacheDir: string;
  /** Files that stay whatever they are. */
  readonly keep: readonly (string | null | undefined)[];
  /** Partial downloads younger than this stay; 0 removes every partial. */
  readonly partialMaxAgeMs: number;
  readonly now: number;
  /** Asked before each removal: false stops the prune (a download started meanwhile). */
  readonly mayContinue: () => boolean;
  /** Whose path rules apply (default: this process's platform). */
  readonly platform?: NodeJS.Platform;
}): Promise<string[]> {
  const cacheDir = resolve(input.cacheDir);
  const platform = input.platform ?? process.platform;
  const keep = new Set(input.keep.filter((path): path is string => typeof path === "string").map((path) => cachePathKey(path, platform)));
  let names: string[];
  try {
    names = await readdir(cacheDir);
  } catch {
    return [];
  }
  const removed: string[] = [];
  for (const name of names) {
    const full = join(cacheDir, name);
    if (keep.has(cachePathKey(full, platform))) continue;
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
 * handoff in memory; the record keeps its prunes away from the file. Handoffs can overlap (a GOAT started meanwhile
 * hands a newer setup.exe to a second helper that waits on the first one's lock), so the record lists every handoff
 * whose helper may still run.
 */
export async function writeHandoffRecord(updatesDir: string, record: HandoffRecord): Promise<void> {
  const live = await readLiveHandoffs(updatesDir, record.at);
  await writeHandoffs(updatesDir, [...live.filter((entry) => cachePathKey(entry.file) !== cachePathKey(record.file)), record]);
}

async function writeHandoffs(updatesDir: string, handoffs: readonly HandoffRecord[]): Promise<void> {
  const target = join(updatesDir, HANDED_OFF_UPDATE_FILE);
  if (handoffs.length === 0) {
    await rm(target, { force: true });
    return;
  }
  await writeFileAtomic(target, JSON.stringify({ handoffs }) + "\n", { mode: 0o600 });
}

function helperAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

function parseHandoff(raw: unknown): HandoffRecord | null {
  if (typeof raw !== "object" || raw === null) return null;
  const entry = raw as Partial<HandoffRecord>;
  if (typeof entry.file !== "string" || entry.file.length === 0) return null;
  const pid = typeof entry.helperPid === "number" && Number.isSafeInteger(entry.helperPid) && entry.helperPid > 0 ? entry.helperPid : null;
  return { file: entry.file, helperPid: pid, at: typeof entry.at === "number" ? entry.at : 0 };
}

async function readLiveHandoffs(updatesDir: string, now: number): Promise<HandoffRecord[]> {
  let raw: unknown;
  try {
    raw = JSON.parse(await readFile(join(updatesDir, HANDED_OFF_UPDATE_FILE), "utf8"));
  } catch {
    return [];
  }
  const list = typeof raw === "object" && raw !== null ? (raw as { handoffs?: unknown }).handoffs : undefined;
  const entries = (Array.isArray(list) ? list : []).map(parseHandoff).filter((entry): entry is HandoffRecord => entry !== null);
  return entries.filter((entry) => (entry.helperPid !== null ? helperAlive(entry.helperPid) : now - entry.at < HANDOFF_WITHOUT_PID_KEEP_MS));
}

/** Every handed-off artifact a helper may still need; handoffs that ended leave the record. */
export async function liveHandoffArtifacts(updatesDir: string, now: number): Promise<string[]> {
  const live = await readLiveHandoffs(updatesDir, now);
  await writeHandoffs(updatesDir, live).catch(() => undefined);
  return live.map((entry) => entry.file);
}
