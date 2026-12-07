// Lifted from GOAT v1 apps/desktop/src/app/DesktopObservability.ts makeRotatingLogFileWriter (adapted:
// plain node:fs instead of Effect, and a Writable so the host's stdout/stderr can be piped into it).
// The live file rotates to <file>.1 .. <file>.<maxFiles> once it passes maxBytes, so one log never
// holds more than maxBytes * (maxFiles + 1). Startup prunes rotation suffixes above maxFiles (only
// canonical integer suffixes, as v1). GOAT 2 additions (perf and logcap review rounds):
// - a managed name (the live file or a backup) that is over the cap (a log from before the cap) or
//   is a symlink or a hard link shared with another file is unlinked at startup and before each
//   rotation. Only the name in the logs folder goes; the file a link points to is never opened,
//   truncated or written. Nothing is trimmed and no temp file is ever made;
// - when the writer cannot establish that its names are safe (a name that cannot be unlinked, a
//   folder at a managed name) it is blocked: nothing is written, and it checks again every 5 s
//   (review logcap6-1/2);
// - each append opens the live file with O_NOFOLLOW (never through a symlink), owner-only when
//   created, and writes only if fstat shows a regular file with exactly one link; a link made after
//   startup therefore never receives a line (review logcap6-1);
// - Node on Windows has no O_NOFOLLOW (nor O_NONBLOCK): OR-ing the undefined flag adds nothing, so
//   the open would follow a symlink (corpus node-windows-no-nofollow-flag). Best effort without the
//   flag, not an atomic no-follow open: the name is lstat'ed before the open, and a link or
//   non-file found there is not opened. A missing name is created only with O_EXCL (fails on any
//   existing name, a dangling link included) and an existing file is opened without O_CREAT, so a
//   link swapped in between cannot create a file elsewhere. Such a link can still be opened for
//   writing (the open's own side effects, e.g. access time, reach its target), but nothing is
//   written: after the open the name must be a non-link with the fd's file id and creation time
//   (and device, when both report one). On a file system without stable file ids that last check
//   proves less;
// - a write larger than maxBytes keeps only its newest bytes.
// Nothing here throws into the app: a failed write, rotation or prune is skipped.
import {
  closeSync,
  constants,
  fstatSync,
  lstatSync,
  mkdirSync,
  openSync,
  readdirSync,
  renameSync,
  rmSync,
  writeSync,
  type BigIntStats,
} from "node:fs";
import { basename, dirname, join } from "node:path";
import { Writable } from "node:stream";

export const LOG_FILE_MAX_BYTES = 10 * 1024 * 1024;

/** Size of the name itself (a symlink is not followed); 0 when it is missing. */
const fileSize = (path: string): number => {
  try {
    return lstatSync(path).size;
  } catch {
    return 0;
  }
};

const exists = (path: string): boolean => {
  try {
    lstatSync(path);
    return true;
  } catch {
    return false;
  }
};

type AppendResult = { readonly kind: "ok" | "unsafe" } | { readonly kind: "full"; readonly size: number };

/** The open flags that keep an append off links and FIFOs; Node on Windows has neither (both undefined). */
export interface LogOpenFlags {
  readonly noFollow: number | undefined;
  readonly nonBlock: number | undefined;
}

/** This platform's flags, read when a write opens the file. */
const platformOpenFlags = (): LogOpenFlags => ({ noFollow: constants.O_NOFOLLOW, nonBlock: constants.O_NONBLOCK });

/**
 * Appends to the live file only when the open fd is a regular file with exactly one link and room
 * for the data under maxBytes (its real size, not a cached one). With O_NOFOLLOW and O_NONBLOCK the
 * open never goes through a symlink and a FIFO swapped in cannot hang the app; owner-only when
 * created. Without them (Windows) the name is checked with lstat around the open instead: best
 * effort, see the header. Throws when the open fails (a symlink, a FIFO with no reader, no
 * permission, a name created meanwhile).
 */
function appendIfSafe(path: string, data: Uint8Array, maxBytes: number, flags: LogOpenFlags): AppendResult {
  const checkName = flags.noFollow === undefined;
  let before: BigIntStats | undefined;
  if (checkName) {
    before = lstatSync(path, { bigint: true, throwIfNoEntry: false });
    if (before !== undefined && !before.isFile()) return { kind: "unsafe" };
  }
  // With no-follow: create when missing. Without: create only a name that was missing, exclusively.
  const create = !checkName ? constants.O_CREAT : before === undefined ? constants.O_CREAT | constants.O_EXCL : 0;
  const fd = openSync(
    path,
    constants.O_WRONLY | constants.O_APPEND | create | (flags.noFollow ?? 0) | (flags.nonBlock ?? 0),
    0o600,
  );
  try {
    const stat = fstatSync(fd, { bigint: true });
    if (!stat.isFile() || stat.nlink !== 1n) return { kind: "unsafe" };
    if (checkName && !(sameFile(stat, before ?? stat) && sameFile(stat, lstatSync(path, { bigint: true, throwIfNoEntry: false })))) {
      return { kind: "unsafe" };
    }
    const size = Number(stat.size);
    if (size > 0 && size + data.byteLength > maxBytes) return { kind: "full", size };
    let written = 0;
    while (written < data.byteLength) written += writeSync(fd, data, written, data.byteLength - written);
    return { kind: "ok" };
  } finally {
    closeSync(fd);
  }
}

/**
 * The open fd and the name are one regular file: the name is no link, with the fd's file id and
 * creation time, and its device when both report one. Observed on Windows (Node 22.14, libuv
 * 1.49.2): lstat of a path reports dev 0 while fstat of the open handle reports the volume serial,
 * with the same ino and birthtime; requiring equal devices there refused every write.
 */
function sameFile(fd: BigIntStats, name: BigIntStats | undefined): boolean {
  if (name === undefined || !name.isFile()) return false;
  if (name.ino !== fd.ino || name.birthtimeNs !== fd.birthtimeNs) return false;
  return name.dev === 0n || fd.dev === 0n || name.dev === fd.dev;
}

/**
 * Brings one managed name within the rules: over the cap, a symlink or a shared hard link -> the name
 * is unlinked (a link's target is untouched). False when the name is a folder, a FIFO, socket or
 * device (left untouched), or could not be unlinked: the writer is then blocked.
 */
export function enforceCap(path: string, maxBytes: number): boolean {
  let stat;
  try {
    stat = lstatSync(path);
  } catch {
    return true;
  }
  if (stat.isDirectory()) return false;
  if (!stat.isFile() && !stat.isSymbolicLink()) return false;
  if (!stat.isSymbolicLink() && stat.nlink <= 1 && stat.size <= maxBytes) return true;
  try {
    rmSync(path, { force: true });
  } catch {
    // Checked below.
  }
  return !exists(path);
}

/** How often a blocked writer checks again whether it may write. */
const BLOCKED_RECHECK_MS = 5_000;

export class RotatingLogFile extends Writable {
  readonly #path: string;
  readonly #maxBytes: number;
  readonly #maxFiles: number;
  readonly #now: () => number;
  readonly #openFlags: () => LogOpenFlags;
  #size = 0;
  /** True while the managed names cannot be made safe: nothing is written. */
  #blocked = false;
  #checkedAt = 0;

  constructor(
    path: string,
    options: {
      readonly maxBytes?: number;
      readonly maxFiles: number;
      readonly now?: () => number;
      /** Tests: the open flags of another platform (Windows has no O_NOFOLLOW / O_NONBLOCK). */
      readonly openFlags?: LogOpenFlags;
    },
  ) {
    super();
    const maxBytes = options.maxBytes ?? LOG_FILE_MAX_BYTES;
    if (!(maxBytes >= 1)) throw new RangeError(`maxBytes must be at least 1, got ${maxBytes}`);
    if (!(options.maxFiles >= 1)) throw new RangeError(`maxFiles must be at least 1, got ${options.maxFiles}`);
    this.#path = path;
    this.#maxBytes = maxBytes;
    this.#maxFiles = options.maxFiles;
    this.#now = options.now ?? Date.now;
    const { openFlags } = options;
    this.#openFlags = openFlags === undefined ? platformOpenFlags : () => openFlags;
    try {
      mkdirSync(dirname(path), { recursive: true });
    } catch {
      // Writes fail quietly below if the folder cannot exist.
    }
    this.#pruneOverflowBackups();
    this.#check();
  }

  /** Every managed name (live and backups 1..maxFiles) within the rules; blocks the writer otherwise. */
  #check(): boolean {
    this.#checkedAt = this.#now();
    let safe = enforceCap(this.#path, this.#maxBytes);
    for (let index = 1; index <= this.#maxFiles; index += 1) {
      safe = enforceCap(this.#suffixed(index), this.#maxBytes) && safe;
    }
    this.#blocked = !safe;
    this.#size = fileSize(this.#path);
    return safe;
  }

  /** Appends bytes, rotating before a write that would pass the cap and after one that did (v1). */
  writeBytes(chunk: Uint8Array): void {
    if (chunk.byteLength === 0) return;
    if (this.#blocked) {
      if (this.#now() - this.#checkedAt < BLOCKED_RECHECK_MS || !this.#check()) return;
    }
    const bytes = chunk.byteLength > this.#maxBytes ? chunk.subarray(chunk.byteLength - this.#maxBytes) : chunk;
    try {
      if (this.#size > 0 && this.#size + bytes.byteLength > this.#maxBytes) this.#rotate();
      // Rotation failed or the writer is blocked: the line is dropped rather than passing the cap.
      if (this.#blocked || this.#size + bytes.byteLength > this.#maxBytes) return;
      let result = appendIfSafe(this.#path, bytes, this.#maxBytes, this.#openFlags());
      if (result.kind === "full") {
        // The file grew outside this writer: rotate by its real size, then try once more.
        this.#size = result.size;
        this.#rotate();
        if (this.#blocked || this.#size + bytes.byteLength > this.#maxBytes) return;
        result = appendIfSafe(this.#path, bytes, this.#maxBytes, this.#openFlags());
      }
      if (result.kind !== "ok") {
        // The live name became a link or something else after startup: stop until a check fixes it.
        this.#block();
        return;
      }
      this.#size += bytes.byteLength;
      if (this.#size > this.#maxBytes) this.#rotate();
    } catch {
      // The open failed (a symlink or FIFO put at the live name, no permission): block, so the next
      // check can unlink a symlink instead of every write retrying the same failing open.
      this.#block();
    }
  }

  #block(): void {
    this.#blocked = true;
    this.#checkedAt = this.#now();
    this.#size = fileSize(this.#path);
  }

  override _write(chunk: unknown, encoding: BufferEncoding, callback: (error?: Error | null) => void): void {
    this.writeBytes(Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk), encoding));
    callback();
  }

  #suffixed(index: number): string {
    return `${this.#path}.${index}`;
  }

  #rotate(): void {
    try {
      // Names that are over the cap or links are unlinked before anything is kept; a folder or a name
      // that cannot be unlinked blocks the writer, so nothing is moved and nothing more is written.
      if (!this.#check()) return;
      rmSync(this.#suffixed(this.#maxFiles), { force: true });
      for (let index = this.#maxFiles - 1; index >= 1; index -= 1) {
        try {
          renameSync(this.#suffixed(index), this.#suffixed(index + 1));
        } catch {
          // No backup at this index yet.
        }
      }
      renameSync(this.#path, this.#suffixed(1));
      this.#size = 0;
    } catch {
      this.#size = fileSize(this.#path);
    }
  }

  #pruneOverflowBackups(): void {
    const directory = dirname(this.#path);
    const name = basename(this.#path);
    let entries: string[];
    try {
      entries = readdirSync(directory);
    } catch {
      return;
    }
    for (const entry of entries) {
      if (!entry.startsWith(`${name}.`)) continue;
      const suffixText = entry.slice(name.length + 1);
      const suffix = Number(suffixText);
      if (!Number.isInteger(suffix) || String(suffix) !== suffixText || suffix <= this.#maxFiles) continue;
      try {
        rmSync(join(directory, entry), { force: true });
      } catch {
        // A backup that cannot be removed (a folder, no permission) is left; it is not ours to force.
      }
    }
  }
}
