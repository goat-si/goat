import { randomUUID } from "node:crypto";
import { constants as fsConstants } from "node:fs";
import { lstat, mkdir, open, readdir, rename, rm } from "node:fs/promises";
import { basename, dirname, join } from "node:path";

const TRANSIENT_RENAME_CODES = new Set(["EPERM", "EBUSY", "EACCES"]);

export interface AtomicFileHandle {
  writeFile(data: string | Uint8Array, encoding?: BufferEncoding): Promise<void>;
  sync(): Promise<void>;
  close(): Promise<void>;
}

export interface AtomicDirHandle {
  sync(): Promise<void>;
  close(): Promise<void>;
}

export interface WriteFileAtomicFsOps {
  readonly mkdir: (dir: string, options: { recursive: true }) => Promise<string | undefined>;
  readonly openFile: (path: string, flags: string, mode: number) => Promise<AtomicFileHandle>;
  readonly openDir: (path: string, flags: number) => Promise<AtomicDirHandle>;
  readonly rename: (from: string, to: string) => Promise<void>;
  readonly rm: (path: string, options: { force: true }) => Promise<void>;
}

export interface WriteFileAtomicOptions {
  readonly mode?: number;
  readonly platform?: NodeJS.Platform;
  readonly fsOps?: Partial<WriteFileAtomicFsOps>;
  readonly renameAttempts?: number;
  readonly sleep?: (ms: number) => Promise<void>;
}

const DEFAULT_FS_OPS: WriteFileAtomicFsOps = {
  mkdir: (dir, options) => mkdir(dir, options),
  openFile: (path, flags, mode) => open(path, flags, mode),
  openDir: (path, flags) => open(path, flags),
  rename: (from, to) => rename(from, to),
  rm: (path, options) => rm(path, options),
};

/**
 * #4764: rename that rides out a moment of antivirus scanning. Right after a ~300 MB installer was written and hashed,
 * Windows Defender may still hold it, and rename answers EPERM/EBUSY/EACCES for a second or two; one failure used to
 * throw away the verified download. Tries up to attempts times with a growing delay (100 ms doubling, at most 1 s;
 * about 6.5 s in all by default), then throws the last error. Other errors throw at once.
 */
export async function renameWithTransientRetry(
  from: string,
  to: string,
  options: {
    readonly attempts?: number;
    readonly rename?: (from: string, to: string) => Promise<void>;
    readonly sleep?: (ms: number) => Promise<void>;
  } = {},
): Promise<void> {
  const attempts = Math.max(1, options.attempts ?? 10);
  const doRename = options.rename ?? rename;
  const sleep = options.sleep ?? ((ms: number) => new Promise<void>((done) => setTimeout(done, ms)));
  for (let attempt = 1; ; attempt++) {
    try {
      await doRename(from, to);
      return;
    } catch (error) {
      const code = (error as NodeJS.ErrnoException).code;
      if (attempt >= attempts || typeof code !== "string" || !TRANSIENT_RENAME_CODES.has(code)) throw error;
      await sleep(Math.min(1000, 100 * 2 ** (attempt - 1)));
    }
  }
}

async function syncParentDirectory(
  directory: string,
  platform: NodeJS.Platform,
  openDir: WriteFileAtomicFsOps["openDir"],
): Promise<void> {
  if (platform === "win32") return;
  const dirHandle = await openDir(directory, fsConstants.O_RDONLY);
  try {
    await dirHandle.sync();
  } finally {
    await dirHandle.close();
  }
}

/**
 * Crash-safe atomic file write with strict durability ordering:
 * 1. Ensure parent directory exists.
 * 2. Create a unique leading-dot sibling temp file exclusively (`wx`, default mode `0o600`).
 * 3. Write the full payload via `fh.writeFile(...)` (no short writes).
 * 4. Flush file data & metadata via `fh.sync()` (`fsync` / `FlushFileBuffers`).
 * 5. Close `fh` BEFORE rename or error cleanup (required on Windows).
 * 6. Atomically rename into place with Windows transient-lock retry.
 * 7. Flush the parent directory on Unix (`O_RDONLY` + `sync()`).
 */
export async function writeFileAtomic(
  targetPath: string,
  content: string,
  options: WriteFileAtomicOptions = {},
): Promise<void> {
  const directory = dirname(targetPath);
  const filename = basename(targetPath);
  const mode = options.mode ?? 0o600;
  const platform = options.platform ?? process.platform;
  const fsOps: WriteFileAtomicFsOps = {
    mkdir: options.fsOps?.mkdir ?? DEFAULT_FS_OPS.mkdir,
    openFile: options.fsOps?.openFile ?? DEFAULT_FS_OPS.openFile,
    openDir: options.fsOps?.openDir ?? DEFAULT_FS_OPS.openDir,
    rename: options.fsOps?.rename ?? DEFAULT_FS_OPS.rename,
    rm: options.fsOps?.rm ?? DEFAULT_FS_OPS.rm,
  };

  await fsOps.mkdir(directory, { recursive: true });
  const tempPath = join(directory, `.${filename}.${process.pid}.${randomUUID()}.tmp`);

  try {
    const fh = await fsOps.openFile(tempPath, "wx", mode);
    try {
      await fh.writeFile(content, "utf8");
      await fh.sync();
    } finally {
      await fh.close();
    }
    await renameWithTransientRetry(tempPath, targetPath, {
      attempts: options.renameAttempts ?? (platform === "win32" ? 6 : 1),
      rename: fsOps.rename,
      ...(options.sleep !== undefined ? { sleep: options.sleep } : {}),
    });
  } catch (error) {
    await fsOps.rm(tempPath, { force: true }).catch(() => undefined);
    throw error;
  }

  await syncParentDirectory(directory, platform, fsOps.openDir);
}

function isPidAlive(pid: number): boolean {
  if (pid === process.pid) return true;
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

function parseEmbeddedPid(entryName: string, prefix: string): number | null {
  if (!entryName.startsWith(prefix) || !entryName.endsWith(".tmp")) return null;
  const middle = entryName.slice(prefix.length, -".tmp".length);
  const dotIndex = middle.indexOf(".");
  if (dotIndex <= 0) return null;
  const pidToken = middle.slice(0, dotIndex);
  if (!/^\d+$/u.test(pidToken)) return null;
  const parsed = Number(pidToken);
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : null;
}

/**
 * Removes crash-torn sibling temp files (`.{targetFilename}.{deadPid}.{uuid}.tmp`) in `directory`.
 * Skips entries owned by live processes (including this process) and never unlinks symlinks or
 * directories.
 */
export async function sweepStaleTempFiles(
  directory: string,
  targetFilename: string,
  options: {
    readonly platform?: NodeJS.Platform;
    readonly isPidAlive?: (pid: number) => boolean;
  } = {},
): Promise<number> {
  const platform = options.platform ?? process.platform;
  const pidAlive = options.isPidAlive ?? isPidAlive;
  const prefix = `.${targetFilename}.`;

  let names: string[];
  try {
    names = await readdir(directory);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return 0;
    throw error;
  }

  let removed = 0;
  for (const name of names) {
    const pid = parseEmbeddedPid(name, prefix);
    if (pid === null || pidAlive(pid)) continue;
    const entryPath = join(directory, name);
    try {
      const st = await lstat(entryPath);
      if (!st.isFile()) continue;
      await rm(entryPath, { force: true });
      removed += 1;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") continue;
      throw error;
    }
  }

  if (removed > 0) {
    await syncParentDirectory(directory, platform, DEFAULT_FS_OPS.openDir);
  }
  return removed;
}

/** Sweeps crash-torn temp files for every desktop update state file in `directory`. */
export async function sweepUpdateStateTempFiles(
  directory: string,
  filenames: readonly string[],
  platform: NodeJS.Platform = process.platform,
): Promise<number> {
  let total = 0;
  for (const filename of filenames) {
    total += await sweepStaleTempFiles(directory, filename, { platform });
  }
  return total;
}
