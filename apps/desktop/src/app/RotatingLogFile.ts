// Lifted from GOAT v1 apps/desktop/src/app/DesktopObservability.ts makeRotatingLogFileWriter (adapted:
// plain node:fs instead of Effect, and a Writable so the host's stdout/stderr can be piped into it).
// The live file rotates to <file>.1 .. <file>.<maxFiles> once it passes maxBytes, so one log never
// holds more than maxBytes * (maxFiles + 1). Startup prunes rotation suffixes above maxFiles (only
// canonical integer suffixes, as v1). GOAT 2 additions (perf and logcap review rounds):
// - a managed name (the live file or a backup) that is over the cap (a log from before the cap) or
//   is a symlink or a hard link shared with another file is unlinked at startup and before each
//   rotation. Only the name in the logs folder goes; the file a link points to is never opened,
//   truncated or written. Nothing is trimmed and no temp file is ever made;
// - a name that cannot be unlinked stops the rotation, and lines are dropped at the cap until a
//   later rotation works;
// - appends open the live file with O_NOFOLLOW (never through a symlink), owner-only when created;
// - a write larger than maxBytes keeps only its newest bytes.
// Nothing here throws into the app: a failed write, rotation or prune is skipped.
import {
  closeSync,
  constants,
  lstatSync,
  mkdirSync,
  openSync,
  readdirSync,
  renameSync,
  rmSync,
  writeSync,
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

/** Appends to a regular file, never through a symlink; creates it owner-only. */
function appendNoFollow(path: string, data: Uint8Array): void {
  const fd = openSync(path, constants.O_WRONLY | constants.O_APPEND | constants.O_CREAT | constants.O_NOFOLLOW, 0o600);
  try {
    let written = 0;
    while (written < data.byteLength) written += writeSync(fd, data, written, data.byteLength - written);
  } finally {
    closeSync(fd);
  }
}

/**
 * A managed log name over the cap, or a symlink or shared hard link, is unlinked (only the name; a
 * link's target is untouched). A folder is left alone. False when the name is still over the cap or
 * still a link.
 */
export function enforceCap(path: string, maxBytes: number): boolean {
  let stat;
  try {
    stat = lstatSync(path);
  } catch {
    return true;
  }
  if (stat.isDirectory()) return true;
  if (!stat.isSymbolicLink() && stat.nlink <= 1 && stat.size <= maxBytes) return true;
  try {
    rmSync(path, { force: true });
  } catch {
    // Checked below.
  }
  return !exists(path);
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
      appendNoFollow(this.#path, bytes);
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
      // A managed name that is over the cap or a link is unlinked before it is kept; one that cannot
      // be stops this rotation, and writes stop at the cap (writeBytes) until a later rotation works.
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
