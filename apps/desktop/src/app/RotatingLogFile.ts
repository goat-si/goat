// Lifted from GOAT v1 apps/desktop/src/app/DesktopObservability.ts makeRotatingLogFileWriter (adapted:
// plain node:fs instead of Effect, and a Writable so the host's stdout/stderr can be piped into it).
// The live file rotates to <file>.1 .. <file>.<maxFiles> once it passes maxBytes, so one log never
// holds more than about maxBytes * (maxFiles + 1). Startup prunes rotation suffixes above maxFiles
// (only canonical integer suffixes, as v1). Log writes never throw: a failed write or rotation only
// re-reads the file size, so logging can never take the app down.
import { appendFileSync, readdirSync, renameSync, rmSync, statSync, mkdirSync } from "node:fs";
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
    mkdirSync(dirname(path), { recursive: true });
    this.#size = fileSize(path);
    this.#pruneOverflowBackups();
  }

  /** Appends bytes, rotating before a write that would pass the cap and after one that did (v1). */
  writeBytes(chunk: Uint8Array): void {
    if (chunk.byteLength === 0) return;
    try {
      if (this.#size > 0 && this.#size + chunk.byteLength > this.#maxBytes) this.#rotate();
      appendFileSync(this.#path, chunk);
      this.#size += chunk.byteLength;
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
      rmSync(join(directory, entry), { force: true });
    }
  }
}
