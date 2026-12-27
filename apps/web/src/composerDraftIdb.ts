// IndexedDB persistence for composer attachment drafts (#5686).
import type { DesktopSnapShotContext } from "./env.d.ts";
import type { ComposerAttachmentDraftEntry } from "./composerAttachmentDrafts";
import type { ComposerThreadTarget } from "./composerDraftStore";
import type { HostClient } from "./host/client.ts";
import { hostDraftScope } from "./host/hostIdentity.ts";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { readAttachmentUpload, startAttachmentUpload, subscribeAttachmentUploadReady } from "./lib/attachmentUploadQueue";
import { GOAT2_ENVIRONMENT_ID } from "./environment";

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
  readonly compressorMissing?: boolean;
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
      ...(entry.compressorMissing ? { compressorMissing: true } : {}),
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
    } as ComposerAttachmentDraftEntry["attachment"];
    if (base.type === "image") base.previewUrl = URL.createObjectURL(file);
    entries.push({
      attachment: base,
      ...(base.type === "file" && stored.hadFilePreview === true ? { previewUrl: URL.createObjectURL(file) } : {}),
      ...(stored.error !== undefined ? { error: stored.error } : {}),
      ...(stored.compressorMissing ? { compressorMissing: true } : {}),
      ...(stored.snapShotContext !== undefined ? { snapShotContext: stored.snapShotContext } : {}),
      ...(stored.pasteChipId !== undefined ? { pasteChipId: stored.pasteChipId } : {}),
      ...(stored.contentHash !== undefined ? { contentHash: stored.contentHash } : {}),
    });
  }
  return entries;
}

/** The same files for another client: the previews of the one that held them end with it. */
export function copyDraftEntries(entries: ReadonlyArray<ComposerAttachmentDraftEntry>): ReadonlyArray<ComposerAttachmentDraftEntry> {
  return reviveEntries({ version: 1, updatedAt: 0, entries: storedEntries(entries) });
}

function mergeRestoredEntries(
  restored: ReadonlyArray<ComposerAttachmentDraftEntry>,
  current: ReadonlyArray<ComposerAttachmentDraftEntry>,
): ReadonlyArray<ComposerAttachmentDraftEntry> {
  if (current.length === 0) return restored;
  const currentIds = new Set(current.map((entry) => entry.attachment.id));
  return [...restored.filter((entry) => !currentIds.has(entry.attachment.id)), ...current];
}

/** The persisted entries of one draft; null for no record, undefined when storage is unavailable or failed. */
async function readComposerAttachmentDraftPersistence(
  key: string,
): Promise<ReadonlyArray<ComposerAttachmentDraftEntry> | null | undefined> {
  const record = await readPersistedDraft(key);
  return record == null ? record : reviveEntries(record);
}

type PersistenceHost = {
  readonly drafts: Map<HostClient, { readonly drafts: Map<string, ReadonlyArray<ComposerAttachmentDraftEntry>> }>;
  readonly clients: ReadonlySet<HostClient>;
  readonly write: (client: HostClient, key: string, entries: ReadonlyArray<ComposerAttachmentDraftEntry>) => void;
  readonly adopt: (client: HostClient, key: string, entries: ReadonlyArray<ComposerAttachmentDraftEntry>) => void;
  readonly remove: (client: HostClient, key: string) => boolean;
};

function synchronizeReadyUploads(host: PersistenceHost): void {
  for (const [client, held] of host.drafts) {
    for (const [key, entries] of held.drafts) {
      let changed = false;
      const next = entries.map((entry) => {
        const upload = readAttachmentUpload(entry.attachment.id, GOAT2_ENVIRONMENT_ID);
        if (
          upload?.status !== "ready" ||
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
      if (changed) host.write(client, key, next);
    }
  }
}

let observingReadyUploads = false;
function observeReadyUploads(host: PersistenceHost): void {
  if (!observingReadyUploads) {
    observingReadyUploads = true;
    subscribeAttachmentUploadReady(() => synchronizeReadyUploads(host));
  }
  // A fast upload can have become ready before the first draft write. Scanning here catches that race;
  // the subscription catches every later transition.
  synchronizeReadyUploads(host);
}

let hydrationStarted = new WeakMap<HostClient, Set<string>>();
let clearsSinceHydration = new WeakMap<HostClient, Set<string>>();

function noteComposerAttachmentDraftWrite(
  client: HostClient,
  key: string,
  entries: ReadonlyArray<ComposerAttachmentDraftEntry>,
): void {
  if (entries.length > 0) {
    clearsSinceHydration.get(client)?.delete(key);
    return;
  }
  let cleared = clearsSinceHydration.get(client);
  if (!cleared) {
    cleared = new Set();
    clearsSinceHydration.set(client, cleared);
  }
  cleared.add(key);
}

function ownsDraft(client: HostClient, key: string): boolean {
  const state = client.getSnapshot?.();
  if (state?.accessRefused || state?.intentionallyClosed || client.storageScope?.startsWith("volatile:")) return false;
  try {
    const parsed: unknown = JSON.parse(key);
    return Array.isArray(parsed) && (parsed[3] ?? null) === hostDraftScope(client);
  } catch { return false; }
}

export async function hydrateDraft(
  host: PersistenceHost,
  client: HostClient,
  key: string,
): Promise<void> {
  if (!ownsDraft(client, key)) return;
  observeReadyUploads(host);
  writeChannel(host);
  let started = hydrationStarted.get(client);
  if (!started) {
    started = new Set();
    hydrationStarted.set(client, started);
  }
  if (started.has(key)) return;
  started.add(key);
  // A write of the same owner's last client (a host restart) that is not on disk yet is the draft.
  const unwritten = unsettledWrites.get(key);
  const restored = unwritten ? copyDraftEntries(unwritten) : await readComposerAttachmentDraftPersistence(key);
  if (!ownsDraft(client, key) || restored == null || restored.length === 0 || clearsSinceHydration.get(client)?.delete(key) === true) return;
  const entries = mergeRestoredEntries(restored, host.drafts.get(client)?.drafts.get(key) ?? []);
  if (entries.length === 0) return;
  host.write(client, key, entries);
  restartRecoveredUploads(key, entries);
}

type PendingWrite = {
  readonly entries: ReadonlyArray<ComposerAttachmentDraftEntry>;
  readonly updatedAt: number;
};

const pendingWrites = new Map<string, PendingWrite>();
/** The newest entries of each draft that no commit holds yet, also when the disk refused them. */
const unsettledWrites = new Map<string, ReadonlyArray<ComposerAttachmentDraftEntry>>();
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
let channelHost: PersistenceHost | undefined;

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

function writeChannel(host: PersistenceHost): BroadcastChannel | null {
  channelHost = host;
  if (typeof BroadcastChannel === "undefined") return null;
  if (channel === undefined) {
    try {
      channel = new BroadcastChannel(WRITE_CHANNEL);
      channel.onmessage = (event) => {
        const message = writeMessage(event.data);
        if (message !== null && message.writer !== writerId && channelHost !== undefined) {
          void adoptRemoteWrite(channelHost, message);
        }
      };
    } catch {
      channel = null;
    }
  }
  return channel;
}

function broadcastWrites(batch: ReadonlyArray<readonly [string, PendingWrite]>): void {
  if (channel == null) return;
  for (const [key, write] of batch) {
    try {
      channel.postMessage({
        type: "write",
        environmentId: GOAT2_ENVIRONMENT_ID,
        key,
        updatedAt: write.updatedAt,
        writer: writerId,
      } satisfies DraftWriteMessage);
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
    const written = await done;
    if (!written) continue;
    for (const [key, write] of batch) if (unsettledWrites.get(key) === write.entries) unsettledWrites.delete(key);
    broadcastWrites(batch);
  }
}

function revokeEntryPreview(entry: ComposerAttachmentDraftEntry): void {
  if (entry.attachment.type === "image") URL.revokeObjectURL(entry.attachment.previewUrl);
  else if (entry.previewUrl) URL.revokeObjectURL(entry.previewUrl);
}

/** Another window on this browser profile committed a draft. Adopt it unless this window wrote a newer revision meanwhile. */
async function adoptRemoteWrite(host: PersistenceHost, message: DraftWriteMessage): Promise<void> {
  if (message.environmentId !== GOAT2_ENVIRONMENT_ID ||
      ![...host.clients].some((client) => ownsDraft(client, message.key))) return;
  const newerLocalWrite = () => (localWriteRevision.get(message.key) ?? 0) > message.updatedAt;
  if (newerLocalWrite()) return;
  const record = await readPersistedDraft(message.key);
  if (record === undefined || newerLocalWrite()) return;
  unsettledWrites.delete(message.key);
  const observingClients = [...host.clients].filter((client) => {
    if (!ownsDraft(client, message.key)) return false;
    const held = host.drafts.get(client);
    return held?.drafts.has(message.key) === true || hydrationStarted.get(client)?.has(message.key) === true;
  });
  if (observingClients.length === 0) {
    localWriteRevision.set(message.key, message.updatedAt);
    return;
  }
  // Reviving image and previewed file entries creates object URLs; only an observing composer owns and revokes them.
  const entries = record === null ? [] : reviveEntries(record);
  for (const client of observingClients) {
    const held = host.drafts.get(client);
    const previous = held?.drafts.get(message.key) ?? [];
    if (entries.length === 0) {
      if (!host.remove(client, message.key)) continue;
    } else {
      host.adopt(client, message.key, entries);
      restartRecoveredUploads(message.key, entries);
    }
    for (const entry of previous) revokeEntryPreview(entry);
  }
  localWriteRevision.set(message.key, message.updatedAt);
}

export function writeDraftPersistence(
  host: PersistenceHost,
  client: HostClient,
  key: string,
  entries: ReadonlyArray<ComposerAttachmentDraftEntry>,
): void {
  if (!ownsDraft(client, key)) return;
  observeReadyUploads(host);
  writeChannel(host);
  // The ready scan can synchronously stamp upload IDs through host.write. Persist the draft memory
  // after that scan rather than the now-stale array this write was asked to queue.
  const currentEntries = entries.length === 0
    ? entries
    : host.drafts.get(client)?.drafts.get(key) ?? entries;
  noteComposerAttachmentDraftWrite(client, key, currentEntries);
  const updatedAt = nextWriteRevision();
  localWriteRevision.set(key, updatedAt);
  pendingWrites.set(key, { entries: currentEntries, updatedAt });
  unsettledWrites.set(key, currentEntries);
  writeChain = writeChain.then(drainPersistenceWrites, drainPersistenceWrites);
}

/** Tests and teardown simulation: wait until every write accepted so far has settled. */
export async function flushDraftPersistence(): Promise<void> {
  await writeChain;
}

export function resetDraftPersistenceForTests(): void {
  hydrationStarted = new WeakMap();
  clearsSinceHydration = new WeakMap();
  localWriteRevision.clear();
  unsettledWrites.clear();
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
export function restartRecoveredUploads(key: string, entries: ReadonlyArray<ComposerAttachmentDraftEntry>): void {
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

export async function clearDraftPersistence(): Promise<void> {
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
