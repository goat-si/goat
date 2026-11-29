// Lifted from GOAT v1 apps/desktop/src/app/DesktopObservability.ts makeRotatingLogFileWriter (adapted:
// plain node:fs instead of Effect, and a Writable so the host's stdout/stderr can be piped into it).
// The live file rotates to <file>.1 .. <file>.<maxFiles> once it passes maxBytes, so one log never
// holds more than maxBytes * (maxFiles + 1). Startup prunes rotation suffixes above maxFiles (only
// canonical integer suffixes, as v1). GOAT 2 additions (review perf-1/2): startup trims a live or
// rotated file already over maxBytes (logs written before the cap existed) to its newest bytes; a
// write larger than maxBytes keeps only its newest bytes; when rotation fails the live file stops
// at maxBytes and further lines are dropped until a rotation succeeds; a file over the cap that
// cannot be trimmed is removed (startup and before each rotation), so the cap holds unless even
// removal fails (review perf2-1); then rotation stops rather than keep it under a rotated name
// (review logcap-2). A trim writes a temp file of its own (unique name, exclusive create) and only
// ever removes that file (review logcap-1). Nothing here throws into the app: a failed write,
// rotation, trim or prune is skipped.
import { randomBytes } from "node:crypto";
import {
  appendFileSync,
  closeSync,
  lstatSync,
  mkdirSync,
  openSync,
  readSync,
  readdirSync,
  renameSync,
  rmSync,
  statSync,
  writeSync,
} from "node:fs";
import { basename, dirname, join } from "node:path";
import { Writable } from "node:stream";

export const LOG_FILE_MAX_BYTES = 10 * 1024 * 1024;

const fileSize = (path: string): number => {
  try {
    return statSync(path).size;
  } catch {
    return 0;
  }
};

/** Writes all of data to fd (the default trim write; tests replace it to fail mid-write). */
function writeAll(fd: number, data: Uint8Array): void {
  let written = 0;
  while (written < data.byteLength) written += writeSync(fd, data, written, data.byteLength - written);
}

/** Names this writer gives its trim temp files: <log>.trim-<pid>-<12 hex>. */
const TRIM_SUFFIX = /^\.trim-\d+-[0-9a-f]{12}$/;

/**
 * Removes this writer's leftover trim temp files for one log (a trim whose write and cleanup both
 * failed leaves one). Only regular files with our exact name pattern are touched, never followed
 * through a symlink. True when none is left (review logcap3-1).
 */
function sweepTrimLeftovers(path: string): boolean {
  const directory = dirname(path);
  const name = basename(path);
  let entries: string[];
  try {
    entries = readdirSync(directory);
  } catch {
    return true;
  }
  let clear = true;
  for (const entry of entries) {
    if (!entry.startsWith(name) || !TRIM_SUFFIX.test(entry.slice(name.length))) continue;
    const leftover = join(directory, entry);
    try {
      if (!lstatSync(leftover).isFile()) continue;
      rmSync(leftover, { force: true });
    } catch {
      // Still there.
    }
    if (existsSafely(leftover)) clear = false;
  }
  return clear;
}

const existsSafely = (path: string): boolean => {
  try {
    lstatSync(path);
    return true;
  } catch {
    return false;
  }
};

/**
 * Keeps only the newest maxBytes of a regular file larger than that. False when it is still over.
 * The temp file is recorded as ours the moment it is created, so a write that fails part way (ENOSPC,
 * EIO) still removes it (review logcap2-1); while an earlier leftover of ours cannot be removed, no
 * new temp file is made, so leftovers stay at most one per log (review logcap3-1).
 */
export function trimToNewest(
  path: string,
  maxBytes: number,
  write: (fd: number, data: Uint8Array) => void = writeAll,
): boolean {
  let temporary: string | null = null;
  try {
    const stat = statSync(path);
    if (!stat.isFile() || stat.size <= maxBytes) return true;
    if (!sweepTrimLeftovers(path)) return false;
    const tail = Buffer.alloc(maxBytes);
    const fd = openSync(path, "r");
    let read = 0;
    try {
      while (read < maxBytes) {
        const n = readSync(fd, tail, read, maxBytes - read, stat.size - maxBytes + read);
        if (n === 0) break;
        read += n;
      }
    } finally {
      closeSync(fd);
    }
    const candidate = `${path}.trim-${process.pid}-${randomBytes(6).toString("hex")}`;
    const out = openSync(candidate, "wx");
    temporary = candidate;
    try {
      write(out, tail.subarray(0, read));
    } finally {
      closeSync(out);
    }
    renameSync(candidate, path);
    temporary = null;
    return true;
  } catch {
    // Only the temp file this call created is removed; nothing else at a similar name is touched.
    if (temporary !== null) {
      try {
        rmSync(temporary, { force: true });
      } catch {
        // Left; sweepTrimLeftovers removes it at the next start or trim, and no new one is made first.
      }
    }
    return fileSize(path) <= maxBytes;
  }
}

/** A managed log over the cap: trimmed to its newest bytes, or removed. False when it is still over. */
export function enforceCap(path: string, maxBytes: number): boolean {
  if (trimToNewest(path, maxBytes)) return true;
  try {
    rmSync(path, { force: true });
  } catch {
    // Cannot remove either.
  }
  return fileSize(path) <= maxBytes;
}

export class RotatingLogFile extends Writable {
  readonly #path: string;
  readonly #maxBytes: number;
  readonly #maxFiles: number;
  #size: number;

  constructor(path: string, options: { readonly maxBytes?: number; readonly maxFiles: number }) {
    super();
    const maxBytes = options.maxBytes ?? LOG_FILE_MAX_BYTES;
    if (!(maxBytes >= 1)) throw new RangeError(`maxBytes must be at least 1, got ${maxBytes}`);
    if (!(options.maxFiles >= 1)) throw new RangeError(`maxFiles must be at least 1, got ${options.maxFiles}`);
    this.#path = path;
    this.#maxBytes = maxBytes;
    this.#maxFiles = options.maxFiles;
    try {
      mkdirSync(dirname(path), { recursive: true });
    } catch {
      // Writes fail quietly below if the folder cannot exist.
    }
    this.#pruneOverflowBackups();
    sweepTrimLeftovers(path);
    for (let index = 1; index <= this.#maxFiles; index += 1) sweepTrimLeftovers(this.#suffixed(index));
    enforceCap(path, maxBytes);
    for (let index = 1; index <= this.#maxFiles; index += 1) enforceCap(this.#suffixed(index), maxBytes);
    this.#size = fileSize(path);
  }

  /** Appends bytes, rotating before a write that would pass the cap and after one that did (v1). */
  writeBytes(chunk: Uint8Array): void {
    if (chunk.byteLength === 0) return;
    const bytes = chunk.byteLength > this.#maxBytes ? chunk.subarray(chunk.byteLength - this.#maxBytes) : chunk;
    try {
      if (this.#size > 0 && this.#size + bytes.byteLength > this.#maxBytes) this.#rotate();
      // Rotation failed: the live file is full, so the line is dropped rather than passing the cap.
      if (this.#size + bytes.byteLength > this.#maxBytes) return;
      appendFileSync(this.#path, bytes);
      this.#size += bytes.byteLength;
      if (this.#size > this.#maxBytes) this.#rotate();
    } catch {
      this.#size = fileSize(this.#path);
    }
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
      // Files a failed startup trim left over the cap are trimmed (or removed) before they are kept;
      // one that can be neither stops this rotation, and writes stop at the cap (writeBytes) until
      // the filesystem lets a later rotation through.
      let withinCap = enforceCap(this.#path, this.#maxBytes);
      for (let index = 1; index < this.#maxFiles; index += 1) {
        withinCap = enforceCap(this.#suffixed(index), this.#maxBytes) && withinCap;
      }
      if (!withinCap) {
        this.#size = fileSize(this.#path);
        return;
      }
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
