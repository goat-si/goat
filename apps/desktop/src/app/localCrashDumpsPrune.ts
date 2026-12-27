// Deferred startup pruning of stale local Crashpad .dmp minidumps. Loaded dynamically after first
// paint so pruning stays out of the desktop boot chunk (bootBundle.test.ts).
import { lstatSync, readdirSync, unlinkSync } from "node:fs";
import { join } from "node:path";

export const DEFAULT_MAX_CRASH_DUMPS = 20;
export const DEFAULT_MAX_CRASH_DUMP_AGE_MS = 7 * 24 * 60 * 60 * 1000;
export const DEFAULT_MAX_CRASH_DUMP_BYTES = 32 * 1024 * 1024;
const MAX_WALK_DEPTH = 4;

export interface PruneCrashDumpsOptions {
  readonly maxCount?: number;
  readonly maxAgeMs?: number;
  readonly maxTotalBytes?: number;
  readonly nowMs?: number;
  readonly log?: (line: string) => void;
}

export interface PruneCrashDumpsResult {
  readonly scanned: number;
  readonly kept: number;
  readonly removed: number;
  readonly removedBytes: number;
}

interface DumpEntry {
  readonly path: string;
  readonly size: number;
  readonly mtimeMs: number;
}

function collectDumps(dir: string, depth: number, out: DumpEntry[]): void {
  if (depth > MAX_WALK_DEPTH) return;
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return;
  }
  for (const entry of entries) {
    if (entry.isSymbolicLink()) continue;
    const fullPath = join(dir, entry.name);
    let st;
    try {
      st = lstatSync(fullPath);
    } catch {
      continue;
    }
    if (st.isSymbolicLink()) continue;
    if (st.isDirectory()) {
      collectDumps(fullPath, depth + 1, out);
    } else if (st.isFile() && entry.name.endsWith(".dmp")) {
      out.push({ path: fullPath, size: st.size, mtimeMs: st.mtimeMs });
    }
  }
}

/**
 * Prunes stale `.dmp` minidumps under `dir` (including Crashpad subfolders `pending/`,
 * `completed/`, `new/`). Keeps the newest dumps within count, age, and total byte budgets using
 * a strict newest-first cutoff, never follows or unlinks symlinks, never touches non-`.dmp`
 * Crashpad metadata files, and never throws.
 */
export function pruneLocalCrashDumps(dir: string, options: PruneCrashDumpsOptions = {}): PruneCrashDumpsResult {
  const empty: PruneCrashDumpsResult = { scanned: 0, kept: 0, removed: 0, removedBytes: 0 };
  let rootStat;
  try {
    rootStat = lstatSync(dir);
  } catch {
    return empty;
  }
  if (rootStat.isSymbolicLink() || !rootStat.isDirectory()) return empty;

  const maxCount = options.maxCount ?? DEFAULT_MAX_CRASH_DUMPS;
  const maxAgeMs = options.maxAgeMs ?? DEFAULT_MAX_CRASH_DUMP_AGE_MS;
  const maxTotalBytes = options.maxTotalBytes ?? DEFAULT_MAX_CRASH_DUMP_BYTES;
  const nowMs = options.nowMs ?? Date.now();

  const dumps: DumpEntry[] = [];
  collectDumps(dir, 0, dumps);
  dumps.sort((a, b) => b.mtimeMs - a.mtimeMs || (a.path < b.path ? 1 : a.path > b.path ? -1 : 0));

  let kept = 0;
  let keptBytes = 0;
  let budgetClosed = false;
  const toDelete: DumpEntry[] = [];
  for (const entry of dumps) {
    const expired = nowMs - entry.mtimeMs > maxAgeMs;
    const fits = !budgetClosed && !expired && kept < maxCount && keptBytes + entry.size <= maxTotalBytes;
    if (fits) {
      kept += 1;
      keptBytes += entry.size;
    } else {
      if (!expired) budgetClosed = true;
      toDelete.push(entry);
    }
  }

  let removed = 0;
  let removedBytes = 0;
  for (const entry of toDelete) {
    try {
      const current = lstatSync(entry.path);
      if (current.isSymbolicLink() || !current.isFile()) continue;
      unlinkSync(entry.path);
      removed += 1;
      removedBytes += entry.size;
    } catch {
      // Best-effort: skip locked or already-removed files without aborting remaining prunes.
    }
  }

  if (options.log && removed > 0) {
    options.log("crash reports: pruned " + removed + " old dump(s) (" + removedBytes + " bytes)");
  }
  return { scanned: dumps.length, kept, removed, removedBytes };
}
