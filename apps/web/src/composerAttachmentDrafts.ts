// goat-si/goat#4259: a composer's staged attachments live here, per host client and draft, so they outlive the composer
// component the way the draft text does (composerDraftStore.ts). Leaving the screen unmounts the composer; the images, their
// previews and their uploads stay until the person removes or sends them. GOAT 1 kept draft images in its module-level
// draft store per thread (apps/web/src/composerDraftStore.ts ComposerThreadDraftState.images @ 916b5ccc1b2).
// #5686: the same staged files are written to IndexedDB (structured-cloned File/Blob data, not expiring object URLs),
// so a desktop quit and relaunch finds them with the persisted text draft. Persistence is best-effort and local to the
// browser profile; removal and send write an empty draft, which deletes the record.
import type { DesktopSnapShotContext } from "./env.d.ts";
import type { HostClient } from "./host/client.ts";
import type { ComposerFileAttachment, ComposerImageAttachment, ComposerThreadTarget } from "./composerDraftStore";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import {
  readAttachmentUpload,
  releaseDraftAttachment,
  startAttachmentUpload,
  subscribeAttachmentUploadReady,
} from "./lib/attachmentUploadQueue";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { installTimelineHost } from "./timeline/hostItems";

/** `preparing`: an image being fitted to 2000 px and compressed under the image limit before its upload starts. */
export type ComposerAttachmentDraftEntry = {
  attachment: ComposerImageAttachment | ComposerFileAttachment;
  previewUrl?: string;
  error?: string;
  snapShotContext?: DesktopSnapShotContext;
  preparing?: boolean;
  /** When set, this upload backs a collapsed pasted-text `.txt` chip shown in LargePasteStrip. */
  pasteChipId?: string;
  /** Synchronous 53-bit content hash (cyrb53) for duplicate paste / attachment detection. */
  contentHash?: string;
};

const EMPTY: ReadonlyArray<ComposerAttachmentDraftEntry> = Object.freeze([]);
/**
 * A client is kept only while it has a staged draft (an emptied client is dropped). While it has one, the client stays
 * installed as the upload host (installTimelineHost), so an image still being prepared or queued when the composer unmounts
 * still uploads; without it the upload failed with "Not connected" while the person was on another screen.
 */
const draftsByClient = new Map<HostClient, { readonly drafts: Map<string, ReadonlyArray<ComposerAttachmentDraftEntry>>; readonly uninstallHost: () => void }>();
/**
 * goat-si/goat#5628: the drafts with a send in flight, per host client. A waiting send (the dock declining an approval,
 * a thread starting) may already name the draft's staged uploads and outlives the composer that started it, so a
 * composer mounted on the draft meanwhile (another chat opened and this one again) finds the hold: it lets none of those
 * uploads go and starts no second send until the first one settles.
 */
const sendingByClient = new Map<HostClient, Set<string>>();
const listeners = new Set<() => void>();
let hydrationStarted = new WeakMap<HostClient, Set<string>>();
let writesSinceHydration = new WeakMap<HostClient, Map<string, ReadonlyArray<ComposerAttachmentDraftEntry>>>();
const knownClients = new Set<HostClient>();

function notify(): void {
  for (const listener of listeners) listener();
}

/** One draft per composer draft key and thread (with the machine a remote thread runs on): a bot's draft (`bot:<id>`)
 * keeps its uploads apart per thread, as the uploads are minted for that thread. */
export function composerAttachmentDraftKey(draftKey: string | null, threadId: string | null, machineNodeId: string | null = null): string {
  return JSON.stringify([draftKey, threadId, machineNodeId]);
}

const DB_NAME = "goat2-composer-attachment-drafts";
const DB_VERSION = 1;
const STORE = "drafts";

type StoredAttachmentDraft = {
  readonly version: 1;
  readonly updatedAt: number;
  readonly entries: ReadonlyArray<StoredEntry>;
};

type StoredEntry = {
  readonly attachment: Record<string, unknown> & {
    readonly type: "image" | "file";
    readonly id: string;
    readonly name: string;
    readonly mimeType: string;
    readonly sizeBytes: number;
    readonly file?: Blob;
    readonly lastModified?: number;
  };
  readonly hadFilePreview?: boolean;
  readonly error?: string;
  readonly snapShotContext?: DesktopSnapShotContext;
  readonly pasteChipId?: string;
  readonly contentHash?: string;
};

const persistenceKey = (key: string): string => JSON.stringify([GOAT2_ENVIRONMENT_ID, key]);

function settle<T>(request: IDBRequest<T>): Promise<T | null> {
  return new Promise((resolve) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => resolve(null);
  });
}

function committed(transaction: IDBTransaction): Promise<boolean> {
  return new Promise((resolve) => {
    transaction.oncomplete = () => resolve(true);
    transaction.onerror = () => resolve(false);
    transaction.onabort = () => resolve(false);
  });
}

let databasePromise: Promise<IDBDatabase | null> | null = null;
function openDatabase(): Promise<IDBDatabase | null> {
  if (typeof indexedDB === "undefined") return Promise.resolve(null);
  databasePromise ??= new Promise((resolve) => {
    let request: IDBOpenDBRequest;
    try {
      request = indexedDB.open(DB_NAME, DB_VERSION);
    } catch {
      resolve(null);
      return;
    }
    request.onupgradeneeded = () => {
      if (!request.result.objectStoreNames.contains(STORE)) request.result.createObjectStore(STORE);
    };
    request.onsuccess = () => {
      const db = request.result;
      db.onversionchange = () => {
        db.close();
        databasePromise = null;
      };
      db.onclose = () => {
        databasePromise = null;
      };
      resolve(db);
    };
    request.onerror = () => resolve(null);
    request.onblocked = () => resolve(null);
  });
  return databasePromise;
}

async function readPersistedDraft(key: string): Promise<StoredAttachmentDraft | null | undefined> {
  const db = await openDatabase();
  if (db === null) return undefined;
  let tx: IDBTransaction;
  try {
    tx = db.transaction(STORE, "readonly");
  } catch {
    return undefined;
  }
  const done = committed(tx);
  const value = await settle<unknown>(tx.objectStore(STORE).get(persistenceKey(key)));
  if (!(await done)) return undefined;
  if (typeof value !== "object" || value === null) return null;
  const record = value as StoredAttachmentDraft;
  return record.version === 1 && Array.isArray(record.entries) ? record : null;
}

function storedEntries(entries: ReadonlyArray<ComposerAttachmentDraftEntry>): ReadonlyArray<StoredEntry> {
  const stored: StoredEntry[] = [];
  for (const entry of entries) {
    // A quit exactly while compression runs cannot resume that compression honestly; it is not persisted half-done.
    if (entry.preparing === true) continue;
    const file = entry.attachment.file;
    if (!(file instanceof Blob)) continue;
    const attachment: StoredEntry["attachment"] = {
      ...entry.attachment,
      type: entry.attachment.type,
      id: entry.attachment.id,
      name: entry.attachment.name,
      mimeType: entry.attachment.mimeType,
      sizeBytes: entry.attachment.sizeBytes,
      file,
      lastModified: file.lastModified,
    };
    if (entry.attachment.type === "image") delete attachment["previewUrl"];
    stored.push({
      attachment,
      ...(entry.attachment.type === "file" && entry.previewUrl ? { hadFilePreview: true } : {}),
      ...(entry.error !== undefined ? { error: entry.error } : {}),
      ...(entry.snapShotContext !== undefined ? { snapShotContext: entry.snapShotContext } : {}),
      ...(entry.pasteChipId !== undefined ? { pasteChipId: entry.pasteChipId } : {}),
      ...(entry.contentHash !== undefined ? { contentHash: entry.contentHash } : {}),
    });
  }
  return stored;
}

function revivedFile(stored: StoredEntry["attachment"]): File | null {
  if (!(stored.file instanceof Blob)) return null;
  const type = typeof stored.mimeType === "string" ? stored.mimeType : "";
  const name = typeof stored.name === "string" ? stored.name : "file";
  const lastModified = typeof stored.lastModified === "number" && Number.isFinite(stored.lastModified) ? stored.lastModified : Date.now();
  if (stored.file instanceof File && stored.file.name === name && stored.file.type === type) return stored.file;
  return new File([stored.file], name, { type, lastModified });
}
function reviveEntries(record: StoredAttachmentDraft): ReadonlyArray<ComposerAttachmentDraftEntry> {
  const entries: ComposerAttachmentDraftEntry[] = [];
  for (const stored of record.entries) {
    const file = revivedFile(stored.attachment);
    if (file === null) continue;
    const base = {
      ...stored.attachment,
      file,
    } as ComposerImageAttachment | ComposerFileAttachment;
    if (base.type === "image") {
      base.previewUrl = URL.createObjectURL(file);
    }
    const entry: ComposerAttachmentDraftEntry = {
      attachment: base,
      ...(base.type === "file" && stored.hadFilePreview === true ? { previewUrl: URL.createObjectURL(file) } : {}),
      ...(stored.error !== undefined ? { error: stored.error } : {}),
      ...(stored.snapShotContext !== undefined ? { snapShotContext: stored.snapShotContext } : {}),
      ...(stored.pasteChipId !== undefined ? { pasteChipId: stored.pasteChipId } : {}),
      ...(stored.contentHash !== undefined ? { contentHash: stored.contentHash } : {}),
    };
    entries.push(entry);
  }
  return entries;
}

type PendingWrite = {
  readonly entries: ReadonlyArray<ComposerAttachmentDraftEntry>;
  readonly updatedAt: number;
};

const pendingWrites = new Map<string, PendingWrite>();
const localWriteRevision = new Map<string, number>();
let writeChain: Promise<void> = Promise.resolve();
let writeClock = 0;

function nextWriteRevision(): number {
  writeClock = Math.max(writeClock + 1, Date.now());
  return writeClock;
}

const WRITE_CHANNEL = "goat2-composer-attachment-drafts";
const writerId = Math.random().toString(36).slice(2, 12);

type DraftWriteMessage = {
  readonly type: "write";
  readonly environmentId: string;
  readonly key: string;
  readonly updatedAt: number;
  readonly writer: string;
};

let channel: BroadcastChannel | null | undefined;

function writeMessage(value: unknown): DraftWriteMessage | null {
  if (typeof value !== "object" || value === null) return null;
  const raw = value as Partial<DraftWriteMessage>;
  return raw.type === "write" &&
    typeof raw.environmentId === "string" &&
    typeof raw.key === "string" &&
    typeof raw.updatedAt === "number" &&
    Number.isFinite(raw.updatedAt) &&
    typeof raw.writer === "string"
    ? raw as DraftWriteMessage
    : null;
}

function writeChannel(): BroadcastChannel | null {
  if (typeof BroadcastChannel === "undefined") return null;
  if (channel === undefined) {
    try {
      channel = new BroadcastChannel(WRITE_CHANNEL);
      channel.onmessage = (event) => {
        const message = writeMessage(event.data);
        if (message !== null && message.writer !== writerId) void adoptRemoteWrite(message);
      };
    } catch {
      channel = null;
    }
  }
  return channel;
}

function broadcastWrites(batch: ReadonlyArray<readonly [string, PendingWrite]>): void {
  const target = writeChannel();
  if (target === null) return;
  for (const [key, write] of batch) {
    try {
      target.postMessage({ type: "write", environmentId: GOAT2_ENVIRONMENT_ID, key, updatedAt: write.updatedAt, writer: writerId } satisfies DraftWriteMessage);
    } catch {
      // Cross-window adoption is best-effort, like the persistence it announces.
    }
  }
}

async function drainPersistenceWrites(): Promise<void> {
  while (pendingWrites.size > 0) {
    const batch = [...pendingWrites.entries()];
    pendingWrites.clear();
    const db = await openDatabase();
    if (db === null) continue;
    let tx: IDBTransaction;
    try {
      tx = db.transaction(STORE, "readwrite", { durability: "strict" });
    } catch {
      continue;
    }
    const done = committed(tx);
    try {
      const store = tx.objectStore(STORE);
      for (const [key, write] of batch) {
        const stored = storedEntries(write.entries);
        if (stored.length === 0) store.delete(persistenceKey(key));
        else {
          const record: StoredAttachmentDraft = { version: 1, updatedAt: write.updatedAt, entries: stored };
          store.put(record, persistenceKey(key));
        }
      }
    } catch {
      tx.abort();
    }
    if (await done) broadcastWrites(batch);
  }
}

function persistDraft(key: string, entries: ReadonlyArray<ComposerAttachmentDraftEntry>): void {
  const updatedAt = nextWriteRevision();
  localWriteRevision.set(key, updatedAt);
  pendingWrites.set(key, { entries, updatedAt });
  writeChain = writeChain.then(drainPersistenceWrites, drainPersistenceWrites);
}

function ensureHeld(client: HostClient): { readonly drafts: Map<string, ReadonlyArray<ComposerAttachmentDraftEntry>>; readonly uninstallHost: () => void } {
  let held = draftsByClient.get(client);
  if (!held) {
    held = { drafts: new Map(), uninstallHost: installTimelineHost(client) };
    draftsByClient.set(client, held);
  }
  return held;
}

function notify(): void {
  for (const listener of listeners) listener();
}

function draftUploadTarget(key: string): { readonly draftTarget?: ComposerThreadTarget } {
  try {
    const parsed: unknown = JSON.parse(key);
    if (!Array.isArray(parsed)) return {};
    const [, threadId, machineNodeId] = parsed;
    return typeof threadId === "string" && machineNodeId === null
      ? { draftTarget: scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) }
      : {};
  } catch {
    return {};
  }
}

/** Rehydrated bytes have no in-memory upload job after a process restart; verify their persisted id or upload again. */
function restartRecoveredUploads(key: string, entries: ReadonlyArray<ComposerAttachmentDraftEntry>): void {
  const target = draftUploadTarget(key);
  for (const entry of entries) {
    if (entry.error || entry.preparing || !entry.attachment.file) continue;
    if (readAttachmentUpload(entry.attachment.id, GOAT2_ENVIRONMENT_ID) !== undefined) continue;
    startAttachmentUpload({
      environmentId: GOAT2_ENVIRONMENT_ID,
      image: entry.attachment,
      ...target,
    });
  }
}

function mergeRestoredEntries(
  restored: ReadonlyArray<ComposerAttachmentDraftEntry>,
  current: ReadonlyArray<ComposerAttachmentDraftEntry>,
): ReadonlyArray<ComposerAttachmentDraftEntry> {
  if (current.length === 0) return restored;
  const currentIds = new Set(current.map((entry) => entry.attachment.id));
  return [...restored.filter((entry) => !currentIds.has(entry.attachment.id)), ...current];
}

function revokeEntryPreview(entry: ComposerAttachmentDraftEntry): void {
  if (entry.attachment.type === "image") URL.revokeObjectURL(entry.attachment.previewUrl);
  else if (entry.previewUrl) URL.revokeObjectURL(entry.previewUrl);
}

function removeHeldDraft(client: HostClient, key: string): boolean {
  const held = draftsByClient.get(client);
  if (!held || !held.drafts.delete(key)) return false;
  if (held.drafts.size === 0) {
    draftsByClient.delete(client);
    held.uninstallHost();
  }
  return true;
}

/** Another window on this browser profile committed a draft. Adopt it unless this window wrote a newer revision meanwhile. */
async function adoptRemoteWrite(message: DraftWriteMessage): Promise<void> {
  if (message.environmentId !== GOAT2_ENVIRONMENT_ID) return;
  const newerLocalWrite = () => (localWriteRevision.get(message.key) ?? 0) > message.updatedAt;
  if (newerLocalWrite()) return;
  const record = await readPersistedDraft(message.key);
  if (record === undefined || newerLocalWrite()) return;
  const hasStoredEntries = record !== null && record.entries.length > 0;
  let changed = false;
  for (const client of knownClients) {
    const held = draftsByClient.get(client);
    const observesKey = held?.drafts.has(message.key) === true || hydrationStarted.get(client)?.has(message.key) === true;
    if (!observesKey) continue;
    const previous = held?.drafts.get(message.key) ?? EMPTY;
    if (!hasStoredEntries) {
      if (!removeHeldDraft(client, message.key)) continue;
    } else if (record !== null) {
      const entries = reviveEntries(record);
      ensureHeld(client).drafts.set(message.key, entries);
      restartRecoveredUploads(message.key, entries);
    }
    for (const entry of previous) revokeEntryPreview(entry);
    changed = true;
  }
  localWriteRevision.set(message.key, message.updatedAt);
  if (changed) notify();
}

// Upload completion can happen while the composer is unmounted. Keep the upload id with the draft entries as soon as
// it is ready, rather than waiting for a mounted React effect that a quit may beat.
subscribeAttachmentUploadReady((imageId, upload) => {
  for (const [client, held] of draftsByClient) {
    for (const [key, entries] of held.drafts) {
      let changed = false;
      const next = entries.map((entry) => {
        if (entry.attachment.id !== imageId) return entry;
        if (
          entry.attachment.uploadedAttachmentId === upload.attachmentId &&
          entry.attachment.uploadEnvironmentId === upload.environmentId
        ) {
          return entry;
        }
        changed = true;
        return {
          ...entry,
          attachment: {
            ...entry.attachment,
            uploadedAttachmentId: upload.attachmentId,
            uploadEnvironmentId: upload.environmentId,
          },
        };
      });
      if (changed) writeComposerAttachmentDraft(client, key, next);
    }
  }
});

function hydrate(client: HostClient, key: string): void {
  writeChannel();
  knownClients.add(client);
  let started = hydrationStarted.get(client);
  if (!started) {
    started = new Set();
    hydrationStarted.set(client, started);
  }
  if (started.has(key)) return;
  started.add(key);
  void readPersistedDraft(key).then((record) => {
    if (record == null) return;
    const restored = reviveEntries(record);
    if (restored.length === 0) return;
    // An attachment added before the restart read returned could not have been a deliberate removal of the restored
    // files: merge it with them. An empty write is a clear/send and still wins outright.
    const written = writesSinceHydration.get(client)?.get(key);
    if (written !== undefined && written.length === 0) return;
    const entries = written === undefined ? restored : mergeRestoredEntries(restored, draftsByClient.get(client)?.drafts.get(key) ?? written);
    if (entries.length === 0) return;
    if (written === undefined) {
      ensureHeld(client).drafts.set(key, entries);
      restartRecoveredUploads(key, entries);
      notify();
    } else {
      writeComposerAttachmentDraft(client, key, entries);
      restartRecoveredUploads(key, entries);
    }
  });
}

export function readComposerAttachmentDraft(client: HostClient, key: string): ReadonlyArray<ComposerAttachmentDraftEntry> {
  const entries = draftsByClient.get(client)?.drafts.get(key);
  if (entries === undefined) hydrate(client, key);
  return entries ?? EMPTY;
}

export function writeComposerAttachmentDraft(
  client: HostClient,
  key: string,
  entries: ReadonlyArray<ComposerAttachmentDraftEntry>,
): void {
  writeChannel();
  knownClients.add(client);
  hydrationStarted.get(client)?.add(key);
  let written = writesSinceHydration.get(client);
  if (!written) {
    written = new Map();
    writesSinceHydration.set(client, written);
  }
  written.set(key, entries);
  persistDraft(key, entries);
  if (entries.length === 0) {
    if (!removeHeldDraft(client, key)) return;
  } else {
    ensureHeld(client).drafts.set(key, entries);
  }
  notify();
}

/** Starts a send from this draft: the function that ends it (once), or null while another send from it is in flight. */
export function beginComposerAttachmentSend(client: HostClient, key: string): (() => void) | null {
  const sending = sendingByClient.get(client) ?? new Set<string>();
  if (sending.has(key)) return null;
  sending.add(key);
  sendingByClient.set(client, sending);
  notify();
  let ended = false;
  return () => {
    if (ended) return;
    ended = true;
    sending.delete(key);
    if (sending.size === 0 && sendingByClient.get(client) === sending) sendingByClient.delete(client);
    notify();
  };
}

export function composerAttachmentSendInFlight(client: HostClient, key: string): boolean {
  return sendingByClient.get(client)?.has(key) ?? false;
}

export function subscribeComposerAttachmentDrafts(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

async function clearComposerAttachmentDraftPersistence(): Promise<void> {
  const db = await openDatabase();
  if (db === null) return;
  try {
    const tx = db.transaction(STORE, "readwrite");
    tx.objectStore(STORE).clear();
    await committed(tx);
  } catch {
    // Best effort, as persistence itself is.
  }
}

/**
 * Tests: a test's staged uploads would otherwise keep running into the next test's host client. The one export also
 * waits for persistence and can simulate process teardown (`releaseUploads: false`) without dropping the host's copy.
 */
export async function __releaseComposerAttachmentDraftsForTests(options?: {
  readonly releaseUploads?: boolean;
  readonly clearPersistence?: boolean;
}): Promise<void> {
  await writeChain;
  if (options?.releaseUploads !== false) {
    for (const { drafts, uninstallHost } of draftsByClient.values()) {
      uninstallHost();
      for (const entries of drafts.values()) {
        for (const entry of entries) {
          releaseDraftAttachment(entry.attachment, GOAT2_ENVIRONMENT_ID);
          if (entry.attachment.type === "image") URL.revokeObjectURL(entry.attachment.previewUrl);
          else if (entry.previewUrl) URL.revokeObjectURL(entry.previewUrl);
        }
      }
    }
  }
  draftsByClient.clear();
  sendingByClient.clear();
  hydrationStarted = new WeakMap();
  writesSinceHydration = new WeakMap();
  knownClients.clear();
  localWriteRevision.clear();
  if (options?.clearPersistence !== false) await clearComposerAttachmentDraftPersistence();
  notify();
}
