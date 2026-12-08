import { lstat, readdir, rm } from "node:fs/promises";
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
