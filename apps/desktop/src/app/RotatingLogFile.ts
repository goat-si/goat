// Adapted from GOAT v1 DesktopObservability.ts (makeRotatingLogFileWriter).
// Batch stream writes to keep file I/O off Electron's main thread. Drain synchronously on exit.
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
import { lstat, open, rename, rm } from "node:fs/promises";
import { basename, dirname, join } from "node:path";
import { Writable } from "node:stream";

export const LOG_FILE_MAX_BYTES = 10 * 1024 * 1024;
const DEFAULT_FLUSH_INTERVAL_MS = 100;
const DEFAULT_FLUSH_THRESHOLD_BYTES = 32 * 1024;

const fileSizeSync = (path: string): number => {
  try {
    return lstatSync(path).size;
  } catch {
    return 0;
  }
};

const fileSizeAsync = async (path: string): Promise<number> => {
  try {
    return (await lstat(path)).size;
  } catch {
    return 0;
  }
};

const existsSync = (path: string): boolean => {
  try {
    lstatSync(path);
    return true;
  } catch {
    return false;
  }
};

const existsAsync = async (path: string): Promise<boolean> => {
  try {
    await lstat(path);
    return true;
  } catch {
    return false;
  }
};

/** Async bigint lstat returning undefined on ENOENT (fs/promises.lstat has no throwIfNoEntry option). */
async function lstatOptionalBigInt(path: string): Promise<BigIntStats | undefined> {
  try {
    return await lstat(path, { bigint: true });
  } catch (error) {
    if ((error as NodeJS.ErrnoException | undefined)?.code === "ENOENT") return undefined;
    throw error;
  }
}

type AppendResult = { readonly kind: "ok" | "unsafe" } | { readonly kind: "full"; readonly size: number };

/** The open flags that keep an append off links and FIFOs; Node on Windows has neither (both undefined). */
export interface LogOpenFlags {
  readonly noFollow: number | undefined;
  readonly nonBlock: number | undefined;
}

const platformOpenFlags = (): LogOpenFlags => ({ noFollow: constants.O_NOFOLLOW, nonBlock: constants.O_NONBLOCK });

// On Windows, lstat can report dev 0 while fstat reports the volume serial for the same file.
function sameFile(fd: BigIntStats, name: BigIntStats | undefined): boolean {
  if (name === undefined || !name.isFile()) return false;
  if (name.ino !== fd.ino || name.birthtimeNs !== fd.birthtimeNs) return false;
  return name.dev === 0n || fd.dev === 0n || name.dev === fd.dev;
}

// Without O_NOFOLLOW, check file identity around open. A swapped link may still open.
// O_EXCL prevents creating a link target. Detecting swaps depends on stable file IDs.
function appendIfSafeSync(path: string, data: Uint8Array, maxBytes: number, flags: LogOpenFlags): AppendResult {
  const checkName = flags.noFollow === undefined;
  let before: BigIntStats | undefined;
  if (checkName) {
    before = lstatSync(path, { bigint: true, throwIfNoEntry: false });
    if (before !== undefined && !before.isFile()) return { kind: "unsafe" };
  }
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
    while (written < data.byteLength) {
      const step = writeSync(fd, data, written, data.byteLength - written);
      if (step <= 0) throw new Error("short log write");
      written += step;
    }
    return { kind: "ok" };
  } finally {
    closeSync(fd);
  }
}

async function appendIfSafeAsync(
  path: string,
  data: Uint8Array,
  maxBytes: number,
  flags: LogOpenFlags,
  hooks?: { readonly shouldAbort?: () => boolean; readonly onWriting?: () => void },
): Promise<AppendResult> {
  const checkName = flags.noFollow === undefined;
  let before: BigIntStats | undefined;
  if (checkName) {
    before = await lstatOptionalBigInt(path);
    if (before !== undefined && !before.isFile()) return { kind: "unsafe" };
  }
  if (hooks?.shouldAbort?.()) return { kind: "ok" };
  const create = !checkName ? constants.O_CREAT : before === undefined ? constants.O_CREAT | constants.O_EXCL : 0;
  const handle = await open(
    path,
    constants.O_WRONLY | constants.O_APPEND | create | (flags.noFollow ?? 0) | (flags.nonBlock ?? 0),
    0o600,
  );
  try {
    const stat = await handle.stat({ bigint: true });
    if (!stat.isFile() || stat.nlink !== 1n) return { kind: "unsafe" };
    if (checkName) {
      const after = await lstatOptionalBigInt(path);
      if (!(sameFile(stat, before ?? stat) && sameFile(stat, after))) {
        return { kind: "unsafe" };
      }
    }
    if (hooks?.shouldAbort?.()) return { kind: "ok" };
    const size = Number(stat.size);
    if (size > 0 && size + data.byteLength > maxBytes) return { kind: "full", size };
    hooks?.onWriting?.();
    let written = 0;
    while (written < data.byteLength) {
      const { bytesWritten } = await handle.write(data, written, data.byteLength - written);
      if (bytesWritten <= 0) throw new Error("short log write");
      written += bytesWritten;
    }
    return { kind: "ok" };
  } finally {
    await handle.close();
  }
}

// Unlink the log entry without touching link targets. Return false to block writes if cleanup fails.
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
  return !existsSync(path);
}

async function enforceCapAsync(path: string, maxBytes: number): Promise<boolean> {
  let stat;
  try {
    stat = await lstat(path);
  } catch {
    return true;
  }
  if (stat.isDirectory()) return false;
  if (!stat.isFile() && !stat.isSymbolicLink()) return false;
  if (!stat.isSymbolicLink() && stat.nlink <= 1 && stat.size <= maxBytes) return true;
  try {
    await rm(path, { force: true });
  } catch {
    // Checked below.
  }
  return !(await existsAsync(path));
}

const BLOCKED_RECHECK_MS = 5_000;

/** Only instances with buffered bytes stay in this set (zero leaks, one process exit hook total). */
const dirtyInstances = new Set<RotatingLogFile>();
let exitHookInstalled = false;

function registerDirty(instance: RotatingLogFile): void {
  dirtyInstances.add(instance);
  if (exitHookInstalled) return;
  exitHookInstalled = true;
  process.on("exit", () => {
    for (const log of [...dirtyInstances]) {
      try {
        log.flushSync();
      } catch {
        // Never throw from process exit.
      }
    }
  });
}

export class RotatingLogFile extends Writable {
  readonly #path: string;
  readonly #maxBytes: number;
  readonly #maxFiles: number;
  readonly #now: () => number;
  readonly #openFlags: () => LogOpenFlags;
  readonly #flushIntervalMs: number;
  readonly #flushThresholdBytes: number;
  #size = 0;
  #blocked = false;
  #checkedAt = 0;
  #pendingChunks: Uint8Array[] = [];
  #pendingHead = 0;
  #pendingBytes = 0;
  #flushTimer: ReturnType<typeof setTimeout> | null = null;
  #kickQueued = false;
  #draining = false;
  #drainPromise: Promise<void> | null = null;
  #inFlightBatch: Uint8Array | null = null;
  #inFlightWritten = false;
  /** Incremented whenever a sync write/flush runs while an async drain is in flight. */
  #syncEpoch = 0;

  constructor(
    path: string,
    options: {
      readonly maxBytes?: number;
      readonly maxFiles: number;
      readonly now?: () => number;
      /** Tests: the open flags of another platform (Windows has no O_NOFOLLOW / O_NONBLOCK). */
      readonly openFlags?: LogOpenFlags;
      readonly flushIntervalMs?: number;
      readonly flushThresholdBytes?: number;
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
    this.#flushIntervalMs = Math.max(0, options.flushIntervalMs ?? DEFAULT_FLUSH_INTERVAL_MS);
    this.#flushThresholdBytes = Math.min(
      this.#maxBytes,
      Math.max(1, options.flushThresholdBytes ?? DEFAULT_FLUSH_THRESHOLD_BYTES),
    );
    try {
      mkdirSync(dirname(path), { recursive: true });
    } catch {
      // Writes fail quietly below if the folder cannot exist.
    }
    this.#pruneOverflowBackups();
    this.#checkSync();
  }

  #checkSync(): boolean {
    this.#checkedAt = this.#now();
    let safe = enforceCap(this.#path, this.#maxBytes);
    for (let index = 1; index <= this.#maxFiles; index += 1) {
      safe = enforceCap(this.#suffixed(index), this.#maxBytes) && safe;
    }
    this.#blocked = !safe;
    this.#size = fileSizeSync(this.#path);
    return safe;
  }

  async #checkAsync(): Promise<boolean> {
    this.#checkedAt = this.#now();
    let safe = await enforceCapAsync(this.#path, this.#maxBytes);
    for (let index = 1; index <= this.#maxFiles; index += 1) {
      safe = (await enforceCapAsync(this.#suffixed(index), this.#maxBytes)) && safe;
    }
    this.#blocked = !safe;
    this.#size = await fileSizeAsync(this.#path);
    return safe;
  }

  #clearFlushTimer(): void {
    if (this.#flushTimer !== null) {
      clearTimeout(this.#flushTimer);
      this.#flushTimer = null;
    }
  }

  #enqueue(chunk: Uint8Array): void {
    if (chunk.byteLength === 0) return;
    if (chunk.byteLength >= this.#maxBytes) {
      this.#pendingChunks = [chunk.subarray(chunk.byteLength - this.#maxBytes)];
      this.#pendingHead = 0;
      this.#pendingBytes = this.#maxBytes;
    } else {
      this.#pendingChunks.push(chunk);
      this.#pendingBytes += chunk.byteLength;
      if (this.#pendingBytes > this.#maxBytes) {
        let excess = this.#pendingBytes - this.#maxBytes;
        while (excess > 0 && this.#pendingHead < this.#pendingChunks.length) {
          const head = this.#pendingChunks[this.#pendingHead];
          if (head === undefined) break;
          if (head.byteLength <= excess) {
            excess -= head.byteLength;
            this.#pendingBytes -= head.byteLength;
            this.#pendingHead += 1;
          } else {
            this.#pendingChunks[this.#pendingHead] = head.subarray(excess);
            this.#pendingBytes -= excess;
            excess = 0;
          }
        }
        if (this.#pendingHead > 32 && this.#pendingHead * 2 >= this.#pendingChunks.length) {
          this.#pendingChunks = this.#pendingChunks.slice(this.#pendingHead);
          this.#pendingHead = 0;
        }
      }
    }
    registerDirty(this);
    if (this.#pendingBytes >= this.#flushThresholdBytes) {
      this.#clearFlushTimer();
      if (!this.#draining && !this.#kickQueued) {
        this.#kickQueued = true;
        queueMicrotask(() => {
          this.#kickQueued = false;
          this.#kickAsyncFlush();
        });
      }
    } else if (this.#flushTimer === null && !this.#draining && !this.#kickQueued) {
      this.#flushTimer = setTimeout(() => {
        this.#flushTimer = null;
        this.#kickAsyncFlush();
      }, this.#flushIntervalMs);
      this.#flushTimer.unref();
    }
  }

  #takePendingBatch(): Uint8Array | null {
    if (this.#pendingBytes === 0) return null;
    const active = this.#pendingHead === 0 ? this.#pendingChunks : this.#pendingChunks.slice(this.#pendingHead);
    const total = this.#pendingBytes;
    this.#pendingChunks = [];
    this.#pendingHead = 0;
    this.#pendingBytes = 0;
    const only = active.length === 1 ? active[0] : undefined;
    return only !== undefined ? only : Buffer.concat(active, total);
  }

  #kickAsyncFlush(): void {
    if (this.#draining || this.#pendingBytes === 0) return;
    this.#draining = true;
    this.#drainPromise = this.#drainAsync();
  }

  async #drainAsync(): Promise<void> {
    try {
      while (this.#pendingBytes > 0) {
        const batch = this.#takePendingBatch();
        if (batch === null) break;
        const epochBefore = this.#syncEpoch;
        this.#inFlightBatch = batch;
        this.#inFlightWritten = false;
        try {
          await this.#writeBytesAsync(batch, epochBefore);
        } finally {
          this.#inFlightBatch = null;
          this.#inFlightWritten = false;
        }
      }
    } finally {
      this.#draining = false;
      this.#drainPromise = null;
      if (this.#pendingBytes === 0) {
        dirtyInstances.delete(this);
      } else if (this.#flushTimer === null && !this.#kickQueued) {
        this.#flushTimer = setTimeout(() => {
          this.#flushTimer = null;
          this.#kickAsyncFlush();
        }, this.#flushIntervalMs);
        this.#flushTimer.unref();
      }
    }
  }

  async flush(): Promise<void> {
    this.#clearFlushTimer();
    this.#kickQueued = false;
    while (this.#pendingBytes > 0 || this.#drainPromise !== null) {
      if (this.#pendingBytes > 0 && !this.#draining) this.#kickAsyncFlush();
      if (this.#drainPromise !== null) await this.#drainPromise;
    }
  }

  /** Synchronously flushes any buffered (and unwritten in-flight) bytes to disk (used on process exit). */
  flushSync(): void {
    this.#clearFlushTimer();
    this.#kickQueued = false;
    const inFlight = this.#inFlightBatch !== null && !this.#inFlightWritten ? this.#inFlightBatch : null;
    if (inFlight !== null) {
      this.#inFlightWritten = true;
      this.#syncEpoch += 1;
    } else if (this.#draining) {
      this.#syncEpoch += 1;
    }
    const pending = this.#takePendingBatch();
    let batch: Uint8Array | null = null;
    if (inFlight !== null && pending !== null) {
      batch = Buffer.concat([inFlight, pending], inFlight.byteLength + pending.byteLength);
    } else {
      batch = inFlight ?? pending;
    }
    if (batch !== null) {
      this.#writeBytesSync(batch);
    }
    if (this.#pendingBytes === 0 && !this.#draining) dirtyInstances.delete(this);
  }

  writeBytes(chunk: Uint8Array): void {
    if (this.#pendingBytes > 0 || (this.#inFlightBatch !== null && !this.#inFlightWritten)) this.flushSync();
    if (chunk.byteLength === 0) return;
    if (this.#draining) this.#syncEpoch += 1;
    this.#writeBytesSync(chunk);
  }

  #writeBytesSync(chunk: Uint8Array): void {
    if (chunk.byteLength === 0) return;
    if (this.#blocked) {
      if (this.#now() - this.#checkedAt < BLOCKED_RECHECK_MS || !this.#checkSync()) return;
    }
    const bytes = chunk.byteLength > this.#maxBytes ? chunk.subarray(chunk.byteLength - this.#maxBytes) : chunk;
    try {
      if (this.#size > 0 && this.#size + bytes.byteLength > this.#maxBytes) this.#rotateSync();
      // Rotation failed or the writer is blocked: the line is dropped rather than passing the cap.
      if (this.#blocked || this.#size + bytes.byteLength > this.#maxBytes) return;
      let result = appendIfSafeSync(this.#path, bytes, this.#maxBytes, this.#openFlags());
      if (result.kind === "full") {
        // The file grew outside this writer: rotate by its real size, then try once more.
        this.#size = result.size;
        this.#rotateSync();
        if (this.#blocked || this.#size + bytes.byteLength > this.#maxBytes) return;
        result = appendIfSafeSync(this.#path, bytes, this.#maxBytes, this.#openFlags());
      }
      if (result.kind !== "ok") {
        // The live name became a link or something else after startup: stop until a check fixes it.
        this.#blockSync();
        return;
      }
      this.#size += bytes.byteLength;
      if (this.#size > this.#maxBytes) this.#rotateSync();
    } catch {
      // The open failed (a symlink or FIFO put at the live name, no permission): block, so the next
      // check can unlink a symlink instead of every write retrying the same failing open.
      this.#blockSync();
    }
  }

  async #writeBytesAsync(chunk: Uint8Array, epochBefore: number): Promise<void> {
    if (chunk.byteLength === 0) return;
    const aborted = () => this.#syncEpoch !== epochBefore;
    const hooks = {
      shouldAbort: aborted,
      onWriting: () => {
        this.#inFlightWritten = true;
      },
    };
    if (this.#blocked) {
      if (this.#now() - this.#checkedAt < BLOCKED_RECHECK_MS || !(await this.#checkAsync())) return;
    }
    if (aborted()) return;
    const bytes = chunk.byteLength > this.#maxBytes ? chunk.subarray(chunk.byteLength - this.#maxBytes) : chunk;
    try {
      if (this.#size > 0 && this.#size + bytes.byteLength > this.#maxBytes) await this.#rotateAsync(epochBefore);
      if (aborted() || this.#blocked || this.#size + bytes.byteLength > this.#maxBytes) return;
      let result = await appendIfSafeAsync(this.#path, bytes, this.#maxBytes, this.#openFlags(), hooks);
      if (aborted()) {
        this.#size = await fileSizeAsync(this.#path);
        return;
      }
      if (result.kind === "full") {
        this.#size = result.size;
        await this.#rotateAsync(epochBefore);
        if (aborted() || this.#blocked || this.#size + bytes.byteLength > this.#maxBytes) return;
        result = await appendIfSafeAsync(this.#path, bytes, this.#maxBytes, this.#openFlags(), hooks);
        if (aborted()) {
          this.#size = await fileSizeAsync(this.#path);
          return;
        }
      }
      if (result.kind !== "ok") {
        await this.#blockAsync();
        return;
      }
      if (this.#syncEpoch !== epochBefore) {
        // A concurrent sync write/flush ran while this async op was in flight; reconcile real size.
        this.#size = await fileSizeAsync(this.#path);
      } else {
        this.#size += bytes.byteLength;
      }
      if (this.#size > this.#maxBytes) await this.#rotateAsync(epochBefore);
    } catch {
      if (aborted()) {
        this.#size = await fileSizeAsync(this.#path);
        return;
      }
      await this.#blockAsync();
    }
  }

  #blockSync(): void {
    this.#blocked = true;
    this.#checkedAt = this.#now();
    this.#size = fileSizeSync(this.#path);
  }

  async #blockAsync(): Promise<void> {
    this.#blocked = true;
    this.#checkedAt = this.#now();
    this.#size = await fileSizeAsync(this.#path);
  }

  override _write(chunk: unknown, encoding: BufferEncoding, callback: (error?: Error | null) => void): void {
    const bytes = Buffer.isBuffer(chunk) ? chunk : chunk instanceof Uint8Array ? chunk : Buffer.from(String(chunk), encoding);
    this.#enqueue(bytes);
    callback();
  }

  override _writev(
    chunks: Array<{ chunk: unknown; encoding: BufferEncoding }>,
    callback: (error?: Error | null) => void,
  ): void {
    for (const { chunk, encoding } of chunks) {
      const bytes = Buffer.isBuffer(chunk) ? chunk : chunk instanceof Uint8Array ? chunk : Buffer.from(String(chunk), encoding);
      this.#enqueue(bytes);
    }
    callback();
  }

  override _final(callback: (error?: Error | null) => void): void {
    void this.flush().then(
      () => callback(),
      () => callback(),
    );
  }

  override _destroy(error: Error | null, callback: (error?: Error | null) => void): void {
    this.#clearFlushTimer();
    this.#kickQueued = false;
    void this.flush().then(
      () => {
        dirtyInstances.delete(this);
        callback(error);
      },
      () => {
        dirtyInstances.delete(this);
        callback(error);
      },
    );
  }

  #suffixed(index: number): string {
    return `${this.#path}.${index}`;
  }

  #rotateSync(): void {
    try {
      if (!this.#checkSync()) return;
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
      this.#size = fileSizeSync(this.#path);
    }
  }

  async #rotateAsync(epochBefore: number): Promise<void> {
    try {
      if (!(await this.#checkAsync())) return;
      await rm(this.#suffixed(this.#maxFiles), { force: true });
      for (let index = this.#maxFiles - 1; index >= 1; index -= 1) {
        try {
          await rename(this.#suffixed(index), this.#suffixed(index + 1));
        } catch {
          // No backup at this index yet.
        }
      }
      await rename(this.#path, this.#suffixed(1));
      this.#size = this.#syncEpoch === epochBefore ? 0 : await fileSizeAsync(this.#path);
    } catch {
      this.#size = await fileSizeAsync(this.#path);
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
