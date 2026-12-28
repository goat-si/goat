// Downloads a pack into the origin's private storage. A worker, because hashing and synchronous file writes would stall the page.
import { officePackFiles, officePackHashes } from "./officePacks.ts";
import type { OfficePackReply, OfficePackRequest } from "./officePackProtocol.ts";
import {
  beforeStall,
  ensureOfficePack,
  OFFICE_PACK_STORAGE_MS,
  OfficePackError,
  officePackProgress,
  verifiedPackBytes,
  type OfficePackStorage,
} from "./officePackStore.ts";

const FOLDER = "office-packs";
const LOCK = "goat-office-packs";
const WRITE_BYTES = 1024 * 1024;

interface SyncAccessHandle {
  truncate(size: number): void;
  write(bytes: Uint8Array, options: { readonly at: number }): number;
  flush(): void;
  close(): void;
}

async function openStorage(): Promise<OfficePackStorage | undefined> {
  try {
    const folder = await (await navigator.storage.getDirectory()).getDirectoryHandle(FOLDER, { create: true });
    return {
      names: async () => {
        const names: string[] = [];
        for await (const name of (folder as unknown as { keys(): AsyncIterable<string> }).keys()) names.push(name);
        return names;
      },
      read: async (name) => {
        try {
          return await (await folder.getFileHandle(name)).getFile();
        } catch (cause) {
          if (cause instanceof DOMException && cause.name === "NotFoundError") return undefined;
          throw cause;
        }
      },
      write: async (name, offset, bytes) => {
        const file = (await folder.getFileHandle(name, { create: true })) as FileSystemFileHandle & {
          createSyncAccessHandle(): Promise<SyncAccessHandle>;
        };
        const handle = await file.createSyncAccessHandle();
        try {
          handle.truncate(offset);
          // In pieces, because the page hears nothing from this worker during a single call.
          for (let done = 0; done < bytes.length; done += WRITE_BYTES) {
            const piece = bytes.subarray(done, done + WRITE_BYTES);
            // A full disk either throws or writes less than asked.
            if (handle.write(piece, { at: offset + done }) !== piece.length) throw new DOMException("The disk is full", "QuotaExceededError");
            working();
          }
          handle.flush();
        } finally {
          handle.close();
        }
      },
      remove: (name) => folder.removeEntry(name),
    };
  } catch {
    // Private windows of some browsers have no storage: the pack then serves from memory and the viewer says so.
    return undefined;
  }
}

const reply = (message: OfficePackReply) => self.postMessage(message);

/**
 * Tells the waiting windows that this download moves. They cannot see it in the folder when nothing is kept there. Only the worker
 * with the lock tells them: another one that moves says nothing about the one they wait for.
 */
const moves = new BroadcastChannel(LOCK);
let holdsLock = false;
let told = -Infinity;
function working(message: OfficePackReply = { type: "working" }): void {
  reply(message);
  if (!holdsLock || performance.now() - told < 500) return;
  told = performance.now();
  moves.postMessage(null);
}

async function run({ pack, recheck }: OfficePackRequest): Promise<void> {
  working();
  const files = officePackFiles(pack);
  let storage = holdsLock ? await beforeStall(openStorage(), OFFICE_PACK_STORAGE_MS).catch(() => undefined) : undefined;
  if (recheck && storage) {
    for (const file of files) {
      working();
      const { read, remove } = storage;
      const check = async () => {
        const stored = await read(file.sha256);
        if (stored && !(await verifiedPackBytes(file, stored).catch(() => undefined))) await remove(file.sha256);
        return true;
      };
      const answered = await beforeStall(check(), OFFICE_PACK_STORAGE_MS).catch((cause: unknown) => !(cause instanceof OfficePackError));
      if (!answered) {
        storage = undefined;
        break;
      }
    }
  }
  const result = await ensureOfficePack(
    files,
    officePackHashes,
    {
      storage,
      onStep: working,
      // Always this page's own origin and a name from the lock, whatever the document is.
      fetch: (asset, init) =>
        fetch(`/office-packs/${asset}`, { ...init, cache: "no-store", credentials: "omit", referrerPolicy: "no-referrer" }),
    },
    new AbortController().signal,
    (receivedBytes, totalBytes) => working({ type: "progress", receivedBytes, totalBytes }),
  );
  reply({ type: "ready", ...result });
}

/** Another window holds the lock: shows how far its download is until this window's turn comes. */
async function followOtherWindow({ pack }: OfficePackRequest, turn: AbortSignal): Promise<void> {
  moves.addEventListener("message", () => reply({ type: "waiting" }), { signal: turn });
  const storage = await openStorage();
  let seen = -1;
  while (storage) {
    await new Promise((resolve) => setTimeout(resolve, 500));
    if (turn.aborted) return;
    const progress = await officePackProgress(officePackFiles(pack), storage);
    if (turn.aborted) return;
    if (progress.receivedBytes === seen) continue;
    seen = progress.receivedBytes;
    // All there: the other window is only finishing, and this one opens in a moment.
    if (progress.receivedBytes < progress.totalBytes) reply({ type: "progress", ...progress });
    reply({ type: "waiting" });
  }
}

async function start(request: OfficePackRequest): Promise<void> {
  if (request.withoutStorage) return run(request);
  reply({ type: "waiting" });
  const turn = new AbortController();
  // Two windows share one folder: the second waits, then finds the files there.
  void followOtherWindow(request, turn.signal).catch(() => undefined);
  return navigator.locks.request(LOCK, () => {
    turn.abort();
    holdsLock = true;
    return run(request);
  });
}

self.addEventListener("message", (event: MessageEvent<OfficePackRequest>) => {
  void start(event.data).catch((cause: unknown) =>
    reply({ type: "error", code: cause instanceof OfficePackError ? cause.code : "office-pack-interrupted" }),
  );
});
