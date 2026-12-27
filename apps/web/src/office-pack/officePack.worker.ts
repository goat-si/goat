// Downloads a pack into the origin's private storage. A worker, because hashing and synchronous file writes would stall the page.
import { officePackFiles, officePackHashes } from "./officePacks.ts";
import type { OfficePackReply, OfficePackRequest } from "./officePackProtocol.ts";
import {
  ensureOfficePack,
  OfficePackError,
  officePackProgress,
  verifiedPackBytes,
  type OfficePackStorage,
} from "./officePackStore.ts";

const FOLDER = "office-packs";
const LOCK = "goat-office-packs";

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
          // A full disk either throws or writes less than asked.
          if (handle.write(bytes, { at: offset }) !== bytes.length) throw new DOMException("The disk is full", "QuotaExceededError");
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

async function run({ pack, recheck }: OfficePackRequest): Promise<void> {
  const files = officePackFiles(pack);
  const storage = await openStorage();
  if (recheck && storage) {
    for (const file of files) {
      const stored = await storage.read(file.sha256).catch(() => undefined);
      if (stored && !(await verifiedPackBytes(file, stored).catch(() => undefined))) {
        await storage.remove(file.sha256).catch(() => undefined);
      }
    }
  }
  const result = await ensureOfficePack(
    files,
    officePackHashes,
    {
      storage,
      // Always this page's own origin and a name from the lock, whatever the document is.
      fetch: (asset, init) =>
        fetch(`/office-packs/${asset}`, { ...init, cache: "no-store", credentials: "omit", referrerPolicy: "no-referrer" }),
    },
    new AbortController().signal,
    (receivedBytes, totalBytes) => reply({ type: "progress", receivedBytes, totalBytes }),
  );
  reply({ type: "ready", ...result });
}

/** Another window holds the lock: shows how far its download is until this window's turn comes. */
async function followOtherWindow({ pack }: OfficePackRequest, turn: AbortSignal): Promise<void> {
  const storage = await openStorage();
  while (storage) {
    await new Promise((resolve) => setTimeout(resolve, 500));
    if (turn.aborted) return;
    const progress = await officePackProgress(officePackFiles(pack), storage);
    if (turn.aborted) return;
    // All there: the other window is only finishing, and this one opens in a moment.
    if (progress.receivedBytes < progress.totalBytes) reply({ type: "progress", ...progress });
  }
}

self.addEventListener("message", (event: MessageEvent<OfficePackRequest>) => {
  // Two windows share one folder: the second waits, then finds the files there.
  const turn = new AbortController();
  void followOtherWindow(event.data, turn.signal).catch(() => undefined);
  void navigator.locks
    .request(LOCK, () => {
      turn.abort();
      return run(event.data);
    })
    .catch((cause: unknown) =>
      reply({ type: "error", code: cause instanceof OfficePackError ? cause.code : "office-pack-interrupted" }),
    );
});
