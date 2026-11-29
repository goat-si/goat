// Lifted from GOAT v1 apps/desktop/src/app/DesktopObservability.ts makeRotatingLogFileWriter (adapted:
// plain node:fs instead of Effect, and a Writable so the host's stdout/stderr can be piped into it).
// The live file rotates to <file>.1 .. <file>.<maxFiles> once it passes maxBytes, so one log never
// holds more than maxBytes * (maxFiles + 1). Startup prunes rotation suffixes above maxFiles (only
// canonical integer suffixes, as v1). GOAT 2 additions (review perf-1/2): startup trims a live or
// rotated file already over maxBytes (logs written before the cap existed) to its newest bytes; a
// write larger than maxBytes keeps only its newest bytes; when rotation fails the live file stops
// at maxBytes and further lines are dropped until a rotation succeeds. Nothing here throws into the
// app: a failed write, rotation, trim or prune is skipped.
import {
  appendFileSync,
  closeSync,
  mkdirSync,
  openSync,
  readSync,
  readdirSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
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

/** Keeps only the newest maxBytes of a regular file larger than that. Errors leave the file as it was. */
function trimToNewest(path: string, maxBytes: number): void {
  try {
    const stat = statSync(path);
    if (!stat.isFile() || stat.size <= maxBytes) return;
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
    const temporary = `${path}.trim`;
    writeFileSync(temporary, tail.subarray(0, read));
    renameSync(temporary, path);
  } catch {
    // Leave it; the next rotation or start tries again.
  }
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
    trimToNewest(path, maxBytes);
    for (let index = 1; index <= this.#maxFiles; index += 1) trimToNewest(this.#suffixed(index), maxBytes);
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
