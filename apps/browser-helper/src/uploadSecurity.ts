// Strict upload path containment and O_NOFOLLOW verification for @goat2/browser-helper.
// Fails closed whenever no authorized roots are configured, a path escapes its root, any
// component below the root is a symlink, or the leaf cannot be opened with O_NOFOLLOW as a regular file.
import * as NodeFs from "node:fs";
import * as NodeOs from "node:os";
import * as NodePath from "node:path";

const MAX_UPLOAD_FILES = 16;
const MAX_UPLOAD_PATH_CHARS = 4096;
const MAX_UPLOAD_FILE_BYTES = 100 * 1024 * 1024;
const MAX_STAGED_DIRS_PER_TAB = 64;
const CONTROL_CHARS_RE = /[\x00-\x1f\x7f]/;
const STAGING_PREFIX = "goat2-bh-up-";
const ORPHAN_MIN_AGE_MS = 20 * 60_000;

/** Reap old staging directories only when their recorded owner is known to have exited. */
export async function sweepOrphanUploadStaging(options?: { readonly baseDir?: string; readonly nowMs?: number }): Promise<void> {
  const baseDir = options?.baseDir ?? NodeOs.tmpdir();
  const now = options?.nowMs ?? Date.now();
  const entries = await NodeFs.promises.readdir(baseDir, { withFileTypes: true });
  for (const entry of entries) {
    const match = /^goat2-bh-up-([1-9][0-9]*)-[a-zA-Z0-9]+$/.exec(entry.name);
    if (!entry.isDirectory() || !match) continue;
    const pid = Number(match[1]);
    if (!Number.isSafeInteger(pid) || pid > 2_147_483_647) continue;
    const path = NodePath.join(baseDir, entry.name);
    try {
      const stat = await NodeFs.promises.lstat(path);
      if (!stat.isDirectory() || now - stat.mtimeMs < ORPHAN_MIN_AGE_MS) continue;
      try { process.kill(pid, 0); continue; } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "ESRCH") continue;
      }
      await NodeFs.promises.rm(path, { recursive: true, force: true });
    } catch { /* A concurrent cleanup or an unreadable directory can be ignored. */ }
  }
}

interface NormalizedRoot {
  readonly rawResolved: string;
  readonly canonical: string;
}

function normalizeAllowedRoots(roots: ReadonlyArray<string>): ReadonlyArray<NormalizedRoot> {
  const out: NormalizedRoot[] = [];
  const seen = new Set<string>();
  for (const raw of roots) {
    if (typeof raw !== "string" || raw.length === 0 || raw.length > MAX_UPLOAD_PATH_CHARS) continue;
    if (CONTROL_CHARS_RE.test(raw) || !NodePath.isAbsolute(raw)) continue;
    try {
      const canonical = NodeFs.realpathSync(raw);
      const stat = NodeFs.statSync(canonical);
      if (!stat.isDirectory()) continue;
      const rawResolved = NodePath.resolve(raw);
      const key = `${rawResolved}\0${canonical}`;
      if (!seen.has(key)) {
        seen.add(key);
        out.push({ rawResolved, canonical });
      }
    } catch {
      // Ignore nonexistent or unreadable roots; if none remain we fail closed.
    }
  }
  return out;
}

function hasRawTraversalSegment(filePath: string): boolean {
  const parts = filePath.split(/[\\/]+/);
  return parts.some((part) => part === "..");
}

function relativeIfWithinPrefix(prefix: string, candidate: string): string | null {
  const rel = NodePath.relative(prefix, candidate);
  if (rel === "" || rel === ".") return null;
  if (rel === ".." || rel.startsWith(`..${NodePath.sep}`) || NodePath.isAbsolute(rel)) return null;
  return rel;
}

function sanitizeStagedBasename(name: string): string {
  const cleaned = name.replace(/[/\\\x00-\x1f\x7f]/g, "");
  if (cleaned.length === 0 || cleaned === "." || cleaned === ".." || cleaned.length > 200) {
    return "upload";
  }
  return cleaned;
}

function copyFdToPrivateStage(fd: number, originalPath: string): { readonly dir: string; readonly path: string } | null {
  let stagedDir: string | null = null;
  let outFd: number | null = null;
  try {
    const st = NodeFs.fstatSync(fd);
    if (!st.isFile() || st.size > MAX_UPLOAD_FILE_BYTES) {
      return null;
    }
    stagedDir = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), `${STAGING_PREFIX}${process.pid}-`));
    if (process.platform !== "win32") {
      NodeFs.chmodSync(stagedDir, 0o700);
    }
    const canonicalDir = NodeFs.realpathSync(stagedDir);
    const basename = sanitizeStagedBasename(NodePath.basename(originalPath));
    const destPath = NodePath.join(canonicalDir, basename);
    const outFlags =
      NodeFs.constants.O_WRONLY |
      NodeFs.constants.O_CREAT |
      NodeFs.constants.O_EXCL |
      (NodeFs.constants.O_NOFOLLOW ?? 0);
    outFd = NodeFs.openSync(destPath, outFlags, 0o600);

    const chunk = Buffer.allocUnsafe(64 * 1024);
    let total = 0;
    for (;;) {
      const n = NodeFs.readSync(fd, chunk, 0, chunk.length, null);
      if (n === 0) break;
      total += n;
      if (total > MAX_UPLOAD_FILE_BYTES) {
        throw new Error("upload_too_large");
      }
      let written = 0;
      while (written < n) {
        written += NodeFs.writeSync(outFd, chunk, written, n - written);
      }
    }
    NodeFs.closeSync(outFd);
    outFd = null;
    const realDest = NodeFs.realpathSync(destPath);
    if (relativeIfWithinPrefix(canonicalDir, realDest) === null) {
      throw new Error("staged_escape");
    }
    return { dir: canonicalDir, path: realDest };
  } catch {
    if (outFd !== null) {
      try {
        NodeFs.closeSync(outFd);
      } catch {
        // Ignore close error.
      }
    }
    if (stagedDir !== null) {
      try {
        NodeFs.rmSync(stagedDir, { recursive: true, force: true });
      } catch {
        // Ignore cleanup error.
      }
    }
    return null;
  }
}

function verifyComponentWalkAndOpenNoFollow(
  canonicalRoot: string,
  relativePath: string,
  stageCopy: boolean,
): { readonly canonical: string; readonly stagedDir?: string; readonly stagedPath?: string } | null {
  const segments = relativePath.split(NodePath.sep).filter((seg) => seg.length > 0 && seg !== ".");
  if (segments.length === 0) return null;

  let leafLstat: NodeFs.Stats | null = null;
  let current = canonicalRoot;
  for (let i = 0; i < segments.length; i += 1) {
    const seg = segments[i];
    if (!seg || seg === "..") return null;
    current = NodePath.join(current, seg);
    let lst: NodeFs.Stats;
    try {
      lst = NodeFs.lstatSync(current);
    } catch {
      return null;
    }
    // Never follow symlinks at any component below the authorized root.
    if (lst.isSymbolicLink()) return null;
    const isLeaf = i === segments.length - 1;
    if (!isLeaf) {
      if (!lst.isDirectory()) return null;
    } else {
      if (!lst.isFile()) return null;
      leafLstat = lst;
    }
  }
  if (!leafLstat) return null;

  // Open the leaf with O_NOFOLLOW (+ O_NONBLOCK to avoid hanging on FIFOs) and bind containment
  // directly to the opened file handle via (dev, ino) identity (POSIX inode & Windows NTFS file index).
  const flags =
    NodeFs.constants.O_RDONLY |
    (NodeFs.constants.O_NOFOLLOW ?? 0) |
    (NodeFs.constants.O_NONBLOCK ?? 0);
  let fd: number | null = null;
  let staged: { readonly dir: string; readonly path: string } | null = null;
  try {
    fd = NodeFs.openSync(current, flags);
    const fstat = NodeFs.fstatSync(fd);
    if (!fstat.isFile()) return null;
    if (fstat.dev !== leafLstat.dev || fstat.ino !== leafLstat.ino) return null;
    // Final canonical containment & handle-identity check while descriptor is still held.
    const real = NodeFs.realpathSync(current);
    if (real !== current) return null;
    if (relativeIfWithinPrefix(canonicalRoot, real) === null) return null;
    const realLstat = NodeFs.lstatSync(real);
    if (realLstat.isSymbolicLink() || realLstat.dev !== fstat.dev || realLstat.ino !== fstat.ino) {
      return null;
    }
    if (stageCopy) {
      // Copy verified bytes directly from the open O_NOFOLLOW fd into a private 0700 directory so
      // Chromium never re-opens a mutable workspace path after async target resolution.
      staged = copyFdToPrivateStage(fd, real);
      if (!staged) return null;
      return { canonical: real, stagedDir: staged.dir, stagedPath: staged.path };
    }
    return { canonical: real };
  } catch {
    if (staged) {
      try {
        NodeFs.rmSync(staged.dir, { recursive: true, force: true });
      } catch {
        // Ignore cleanup error.
      }
    }
    return null;
  } finally {
    if (fd !== null) {
      try {
        NodeFs.closeSync(fd);
      } catch {
        // Ignore close error.
      }
    }
  }
}

export type UploadValidationResult =
  | { readonly ok: true; readonly canonicalFiles: ReadonlyArray<string> }
  | { readonly ok: false; readonly reason: "params_not_allowed" };

export type UploadStagingResult =
  | {
      readonly ok: true;
      readonly stagedFiles: ReadonlyArray<string>;
      readonly cleanup: () => void;
    }
  | { readonly ok: false; readonly reason: "params_not_allowed" };

const tabUploadCleanups = new Map<string, Array<() => void>>();

let exitHookRegistered = false;
function ensureExitCleanupHook(): void {
  if (exitHookRegistered) return;
  exitHookRegistered = true;
  process.once("exit", () => {
    cleanupAllUploadStaging();
  });
}

export function trackTabUploadStaging(tabId: string, cleanup: () => void): void {
  ensureExitCleanupHook();
  let list = tabUploadCleanups.get(tabId);
  if (!list) {
    list = [];
    tabUploadCleanups.set(tabId, list);
  }
  list.push(cleanup);
  while (list.length > MAX_STAGED_DIRS_PER_TAB) {
    const oldest = list.shift();
    oldest?.();
  }
}

export function cleanupTabUploadStaging(tabId: string): void {
  const list = tabUploadCleanups.get(tabId);
  if (!list) return;
  tabUploadCleanups.delete(tabId);
  for (const fn of list) {
    try {
      fn();
    } catch {
      // Ignore cleanup error.
    }
  }
}

export function cleanupAllUploadStaging(): void {
  for (const tabId of [...tabUploadCleanups.keys()]) {
    cleanupTabUploadStaging(tabId);
  }
}

/**
 * Validates all upload file paths against the authorized roots with symlink-free component
 * walking and `O_NOFOLLOW` verification. Always fails closed when `allowedRoots` is empty.
 */
export function validateUploadFiles(
  files: unknown,
  allowedRoots: ReadonlyArray<string> | undefined,
): UploadValidationResult {
  if (
    !Array.isArray(files) ||
    files.length === 0 ||
    files.length > MAX_UPLOAD_FILES ||
    !files.every(
      (f): f is string =>
        typeof f === "string" &&
        f.length > 0 &&
        f.length <= MAX_UPLOAD_PATH_CHARS &&
        !CONTROL_CHARS_RE.test(f),
    )
  ) {
    return { ok: false, reason: "params_not_allowed" };
  }

  if (!allowedRoots || allowedRoots.length === 0) {
    return { ok: false, reason: "params_not_allowed" };
  }
  const roots = normalizeAllowedRoots(allowedRoots);
  if (roots.length === 0) {
    return { ok: false, reason: "params_not_allowed" };
  }

  const canonicalFiles: string[] = [];
  for (const filePath of files) {
    if (!NodePath.isAbsolute(filePath) || hasRawTraversalSegment(filePath)) {
      return { ok: false, reason: "params_not_allowed" };
    }
    const normalizedInput = NodePath.resolve(filePath);
    let verified: { readonly canonical: string } | null = null;
    for (const root of roots) {
      const rel =
        relativeIfWithinPrefix(root.canonical, normalizedInput) ??
        relativeIfWithinPrefix(root.rawResolved, normalizedInput);
      if (rel === null) continue;
      verified = verifyComponentWalkAndOpenNoFollow(root.canonical, rel, false);
      if (verified !== null) break;
    }
    if (verified === null) {
      return { ok: false, reason: "params_not_allowed" };
    }
    canonicalFiles.push(verified.canonical);
  }
  return { ok: true, canonicalFiles };
}

/**
 * Validates all upload file paths and copies their verified bytes directly from the open
 * `O_NOFOLLOW` descriptors into private `0700` helper-owned staging directories so Chromium
 * never re-opens a mutable workspace path.
 */
export function stageUploadFiles(
  files: unknown,
  allowedRoots: ReadonlyArray<string> | undefined,
): UploadStagingResult {
  if (
    !Array.isArray(files) ||
    files.length === 0 ||
    files.length > MAX_UPLOAD_FILES ||
    !files.every(
      (f): f is string =>
        typeof f === "string" &&
        f.length > 0 &&
        f.length <= MAX_UPLOAD_PATH_CHARS &&
        !CONTROL_CHARS_RE.test(f),
    )
  ) {
    return { ok: false, reason: "params_not_allowed" };
  }

  if (!allowedRoots || allowedRoots.length === 0) {
    return { ok: false, reason: "params_not_allowed" };
  }
  const roots = normalizeAllowedRoots(allowedRoots);
  if (roots.length === 0) {
    return { ok: false, reason: "params_not_allowed" };
  }

  const stagedFiles: string[] = [];
  const stagedDirs: string[] = [];
  const cleanup = (): void => {
    for (const dir of stagedDirs) {
      try {
        NodeFs.rmSync(dir, { recursive: true, force: true });
      } catch {
        // Ignore cleanup error.
      }
    }
    stagedDirs.length = 0;
  };

  for (const filePath of files) {
    if (!NodePath.isAbsolute(filePath) || hasRawTraversalSegment(filePath)) {
      cleanup();
      return { ok: false, reason: "params_not_allowed" };
    }
    const normalizedInput = NodePath.resolve(filePath);
    let verified: { readonly canonical: string; readonly stagedDir?: string; readonly stagedPath?: string } | null = null;
    for (const root of roots) {
      const rel =
        relativeIfWithinPrefix(root.canonical, normalizedInput) ??
        relativeIfWithinPrefix(root.rawResolved, normalizedInput);
      if (rel === null) continue;
      verified = verifyComponentWalkAndOpenNoFollow(root.canonical, rel, true);
      if (verified !== null) break;
    }
    if (verified === null || !verified.stagedDir || !verified.stagedPath) {
      cleanup();
      return { ok: false, reason: "params_not_allowed" };
    }
    stagedDirs.push(verified.stagedDir);
    stagedFiles.push(verified.stagedPath);
  }
  return { ok: true, stagedFiles, cleanup };
}
