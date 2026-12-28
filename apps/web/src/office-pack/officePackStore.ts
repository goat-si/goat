// Downloads, checks and keeps the files of an Office viewer pack. Runs in officePack.worker.ts. Storage and network come from
// the caller, so every failure here has a test without a browser.
//
// A file is trusted only for its SHA-256, which the signed app pins (office-packs.lock.json). It is checked after the download
// and again each time an engine reads it (officePackFiles.ts), so what is on disk is never trusted for being there.

export interface OfficePackFileSpec {
  readonly name: string;
  /** The name it is published under: its content hash plus how it is packed. */
  readonly asset: string;
  readonly sha256: string;
  readonly bytes: number;
  readonly downloadBytes: number;
  readonly encoding: "gzip" | "identity";
}

export type OfficePackFailureCode =
  | "office-pack-offline"
  | "office-pack-unavailable"
  | "office-pack-interrupted"
  | "office-pack-damaged";

export class OfficePackError extends Error {
  readonly code: OfficePackFailureCode;
  constructor(code: OfficePackFailureCode) {
    super(code);
    this.name = "OfficePackError";
    this.code = code;
  }
}

export interface OfficePackStorage {
  names(): Promise<readonly string[]>;
  /** The stored file, or undefined when there is none. */
  read(name: string): Promise<Blob | undefined>;
  /** Replaces the file's content from `offset` on. Rejects when the disk is full. */
  write(name: string, offset: number, bytes: Uint8Array): Promise<void>;
  remove(name: string): Promise<void>;
}

export interface OfficePackDeps {
  /** Undefined when this browser gives the page no private storage. */
  readonly storage: OfficePackStorage | undefined;
  readonly fetch: (asset: string, init: { readonly headers: Record<string, string>; readonly signal: AbortSignal }) => Promise<Response>;
  /** How long a download may go without a byte before it counts as interrupted. */
  readonly stallMs?: number;
  /** How long one step in the storage may take before the download goes on without it. */
  readonly storageMs?: number;
  /** Called after every storage step and unpacked chunk: the work moves although no new byte arrived. */
  readonly onStep?: () => void;
}

export interface OfficePackResult {
  readonly files: Readonly<Record<string, Blob>>;
  /** False when the files could not be kept: they serve this view from memory and download again next time. */
  readonly saved: boolean;
}

const DEFAULT_STALL_MS = 30_000;
export const OFFICE_PACK_STORAGE_MS = 20_000;
/** Another zlib may pack a file a little differently, so the pinned download size is not a limit. The unpacked size is. */
const PACKED_SLACK_BYTES = 64 * 1024;

const partName = (file: OfficePackFileSpec): string => `${file.sha256}.part`;

async function sha256Hex(bytes: Uint8Array<ArrayBuffer>): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** The file's bytes when they are exactly the pinned ones. */
export async function verifiedPackBytes(file: OfficePackFileSpec, blob: Blob): Promise<Uint8Array<ArrayBuffer> | undefined> {
  if (blob.size !== file.bytes) return undefined;
  const bytes = new Uint8Array(await blob.arrayBuffer());
  return (await sha256Hex(bytes)) === file.sha256 ? bytes : undefined;
}

function join(chunks: readonly Uint8Array[], size: number): Uint8Array<ArrayBuffer> {
  const joined = new Uint8Array(size);
  let offset = 0;
  for (const chunk of chunks) {
    joined.set(chunk, offset);
    offset += chunk.length;
  }
  return joined;
}

/** Unpacks to at most `limit` bytes, so a hostile answer cannot expand without bound. */
async function gunzip(packed: Uint8Array<ArrayBuffer>, limit: number, onStep?: () => void): Promise<Uint8Array<ArrayBuffer> | undefined> {
  const reader = new Blob([packed]).stream().pipeThrough(new DecompressionStream("gzip")).getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) return join(chunks, size);
      size += value.length;
      if (size > limit) {
        await reader.cancel().catch(() => undefined);
        return undefined;
      }
      chunks.push(value);
      onStep?.();
    }
  } catch {
    return undefined;
  }
}

/** The next answer, or a rejection when there is none for `stallMs`. */
export async function beforeStall<T>(answer: Promise<T>, stallMs: number): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      answer,
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new OfficePackError("office-pack-interrupted")), stallMs);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

/** After one step without an answer the storage is not asked again: the pack then comes from memory, as on a full disk. */
function limitStorage(storage: OfficePackStorage, limitMs: number, onStep?: () => void): OfficePackStorage {
  let silent = false;
  const limited =
    <A extends readonly unknown[], T>(step: (...args: A) => Promise<T>) =>
    async (...args: A): Promise<T> => {
      if (silent) throw new OfficePackError("office-pack-interrupted");
      try {
        return await beforeStall(step(...args), limitMs);
      } catch (cause) {
        silent ||= cause instanceof OfficePackError;
        throw cause;
      } finally {
        onStep?.();
      }
    };
  return {
    names: limited(storage.names),
    read: limited(storage.read),
    write: limited(storage.write),
    remove: limited(storage.remove),
  };
}

function resumesAt(response: Response, offset: number): boolean {
  const range = /^bytes (\d+)-\d+\/(?:\d+|\*)$/.exec(response.headers.get("content-range")?.trim() ?? "");
  return response.status === 206 && range !== null && Number(range[1]) === offset;
}

interface Download {
  readonly bytes: Uint8Array<ArrayBuffer>;
  readonly saved: boolean;
}

async function download(
  file: OfficePackFileSpec,
  deps: OfficePackDeps,
  signal: AbortSignal,
  onReceived: (bytes: number) => void,
): Promise<Download> {
  const { storage } = deps;
  const stallMs = deps.stallMs ?? DEFAULT_STALL_MS;
  const limit = file.bytes + PACKED_SLACK_BYTES;
  let saved = storage !== undefined;
  const keep = async (offset: number, bytes: Uint8Array) => {
    if (!saved || !storage) return;
    await storage.write(partName(file), offset, bytes).catch(() => {
      saved = false;
    });
  };

  const part = await storage?.read(partName(file)).catch(() => undefined);
  const resumed =
    part && part.size > 0 && part.size <= limit
      ? await beforeStall(part.arrayBuffer(), deps.storageMs ?? OFFICE_PACK_STORAGE_MS).catch(() => undefined)
      : undefined;
  deps.onStep?.();
  const prefix = resumed && new Uint8Array(resumed);
  let chunks: Uint8Array[] = prefix ? [prefix] : [];
  let size = prefix?.length ?? 0;

  const request = async (offset: number) => {
    const unanswered = new AbortController();
    try {
      return await beforeStall(
        deps.fetch(file.asset, {
          headers: offset > 0 ? { range: `bytes=${offset}-` } : {},
          signal: AbortSignal.any([signal, unanswered.signal]),
        }),
        stallMs,
      );
    } catch {
      unanswered.abort();
      signal.throwIfAborted();
      throw new OfficePackError("office-pack-offline");
    }
  };

  let response = await request(size);
  if (size > 0 && !resumesAt(response, size)) {
    // The server answered with the whole file, or cannot continue this part: start the file again.
    chunks = [];
    size = 0;
    if (response.status !== 200) {
      void response.body?.cancel().catch(() => undefined);
      onReceived(0);
      response = await request(0);
    }
  }
  if (size === 0) await keep(0, new Uint8Array(0));
  // The desktop relay and proxies answer 502 to 504 when they cannot reach the release.
  if (response.status >= 502 && response.status <= 504) throw new OfficePackError("office-pack-offline");
  if (!response.ok || !response.body || (size === 0 && response.status !== 200)) throw new OfficePackError("office-pack-unavailable");

  onReceived(size);
  const reader = response.body.getReader();
  try {
    while (true) {
      const { done, value } = await beforeStall(reader.read(), stallMs).catch(() => {
        signal.throwIfAborted();
        throw new OfficePackError("office-pack-interrupted");
      });
      signal.throwIfAborted();
      if (done) break;
      if (size + value.length > limit) {
        await storage?.remove(partName(file)).catch(() => undefined);
        throw new OfficePackError("office-pack-damaged");
      }
      await keep(size, value);
      chunks.push(value);
      size += value.length;
      onReceived(size);
    }
  } finally {
    void reader.cancel().catch(() => undefined);
  }

  const packed = join(chunks, size);
  const declared = Number(response.headers.get("content-range")?.split("/")[1] ?? response.headers.get("content-length") ?? NaN);
  if (!response.headers.has("content-encoding") && Number.isSafeInteger(declared) && size < declared) {
    throw new OfficePackError("office-pack-interrupted");
  }
  const bytes = file.encoding === "gzip" ? await gunzip(packed, file.bytes, deps.onStep) : packed;
  if (!bytes || bytes.length !== file.bytes || (await sha256Hex(bytes)) !== file.sha256) {
    // Never resume from bytes that turned out wrong.
    await storage?.remove(partName(file)).catch(() => undefined);
    throw new OfficePackError("office-pack-damaged");
  }
  return { bytes, saved };
}

/** How much of a pack is stored so far: what a window shows while another one downloads it. */
export async function officePackProgress(
  files: readonly OfficePackFileSpec[],
  storage: OfficePackStorage,
): Promise<{ readonly receivedBytes: number; readonly totalBytes: number }> {
  let receivedBytes = 0;
  let totalBytes = 0;
  for (const file of files) {
    totalBytes += file.downloadBytes;
    if ((await storage.read(file.sha256).catch(() => undefined))?.size === file.bytes) receivedBytes += file.downloadBytes;
    else receivedBytes += Math.min((await storage.read(partName(file)).catch(() => undefined))?.size ?? 0, file.downloadBytes);
  }
  return { receivedBytes, totalBytes };
}

/**
 * Answers every file of a pack, downloading the ones that are missing. `keep` holds the content hashes of all packs of this app
 * version: once the pack is complete, anything else in the folder belongs to an older version and is removed.
 */
export async function ensureOfficePack(
  files: readonly OfficePackFileSpec[],
  keep: ReadonlySet<string>,
  deps: OfficePackDeps,
  signal: AbortSignal,
  onProgress: (receivedBytes: number, totalBytes: number) => void,
): Promise<OfficePackResult> {
  const storage = deps.storage && limitStorage(deps.storage, deps.storageMs ?? OFFICE_PACK_STORAGE_MS, deps.onStep);
  const found: Record<string, Blob> = {};
  const missing: OfficePackFileSpec[] = [];
  for (const file of files) {
    const stored = await storage?.read(file.sha256).catch(() => undefined);
    if (stored?.size === file.bytes) found[file.name] = stored;
    else missing.push(file);
  }

  let saved = storage !== undefined || missing.length === 0;
  const total = missing.reduce((sum, file) => sum + file.downloadBytes, 0);
  let finished = 0;
  if (missing.length > 0) onProgress(0, total);
  for (const file of missing) {
    signal.throwIfAborted();
    const done = await download(file, { ...deps, storage }, signal, (received) =>
      onProgress(finished + Math.min(received, file.downloadBytes), total),
    );
    finished += file.downloadBytes;
    onProgress(finished, total);
    let blob: Blob = new Blob([done.bytes]);
    let stored = done.saved;
    if (storage) {
      // Free the packed copy first: both together may not fit.
      await storage.remove(partName(file)).catch(() => undefined);
      stored = await storage.write(file.sha256, 0, done.bytes).then(
        () => true,
        () => false,
      );
      if (stored) blob = (await storage.read(file.sha256).catch(() => undefined)) ?? blob;
      else await storage.remove(file.sha256).catch(() => undefined);
    }
    if (!stored) saved = false;
    found[file.name] = blob;
  }

  if (storage) {
    for (const name of await storage.names().catch(() => [])) {
      if (!keep.has(name.replace(/\.part$/, ""))) await storage.remove(name).catch(() => undefined);
    }
  }
  return { files: found, saved };
}
