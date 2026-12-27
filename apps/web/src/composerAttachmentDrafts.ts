// goat-si/goat#4259: a composer's staged attachments live here, per host client and draft, so they outlive the composer
// component the way the draft text does (composerDraftStore.ts). Leaving the screen unmounts the composer; the images, their
// previews and their uploads stay until the person removes or sends them. GOAT 1 kept draft images in its module-level
// draft store per thread (apps/web/src/composerDraftStore.ts ComposerThreadDraftState.images @ 916b5ccc1b2).
// #5686: the same staged files are written to IndexedDB (structured-cloned File/Blob data, not expiring object URLs),
// so a desktop quit and relaunch finds them with the persisted text draft. Persistence is best-effort and local to the
// browser profile; removal and send write an empty draft, which deletes the record.
import { setUpdateDraftBlocker } from "./desktop/updateDraftGuard";
import type { DesktopSnapShotContext } from "./env.d.ts";
import type { HostClient } from "./host/client.ts";
import { hostDraftScope } from "./host/hostIdentity.ts";
import { registerTypedCarrier } from "./host/ownerHandover.ts";
import type { ComposerFileAttachment, ComposerImageAttachment } from "./composerDraftStore";
import { forgetOwnerUpload, releaseDraftAttachment } from "./lib/attachmentUploadQueue";
import {
  clearDraftPersistence,
  copyDraftEntries,
  flushDraftPersistence,
  hydrateDraft as hydratePersistedDraft,
  resetDraftPersistenceForTests,
  restartRecoveredUploads,
  writeDraftPersistence,
} from "./composerDraftIdb.ts";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { installTimelineHost } from "./timeline/hostItems";

/** `preparing`: an image being fitted to 2000 px and compressed under the image limit before its upload starts. */
export type ComposerAttachmentDraftEntry = {
  attachment: ComposerImageAttachment | ComposerFileAttachment;
  previewUrl?: string;
  error?: string;
  snapShotContext?: DesktopSnapShotContext;
  preparing?: boolean;
  /** The image compressor did not load, so the error can be tried again. */
  compressorMissing?: boolean;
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
const knownClients = new Set<HostClient>();

function notify(): void {
  for (const listener of listeners) listener();
}

/** One draft per composer draft key and thread (with the machine a remote thread runs on): a bot's draft (`bot:<id>`)
 * keeps its uploads apart per thread, as the uploads are minted for that thread. */
export function composerAttachmentDraftKey(draftKey: string | null, threadId: string | null, machineNodeId: string | null = null, scope?: string | null): string {
  return JSON.stringify(scope ? [draftKey, threadId, machineNodeId, scope] : [draftKey, threadId, machineNodeId]);
}

const persistenceHost = {
  drafts: draftsByClient,
  clients: knownClients,
  write: writeComposerAttachmentDraft,
  adopt: adoptPersistedDraft,
  remove: removePersistedDraft,
};

function persistDraft(client: HostClient, key: string, entries: ReadonlyArray<ComposerAttachmentDraftEntry>): void {
  writeDraftPersistence(persistenceHost, client, key, entries);
}

function ensureHeld(client: HostClient): { readonly drafts: Map<string, ReadonlyArray<ComposerAttachmentDraftEntry>>; readonly uninstallHost: () => void } {
  let held = draftsByClient.get(client);
  if (!held) {
    const uninstall = installTimelineHost(client);
    const stop = client.subscribeConnection?.(() => {
      if (!client.getSnapshot().accessRefused && !client.getSnapshot().intentionallyClosed) return;
      const old = draftsByClient.get(client);
      if (!old) return;
      draftsByClient.delete(client);
      knownClients.delete(client);
      setUpdateDraftBlocker("unsent-attachments", draftsByClient.size > 0);
      old.uninstallHost();
      for (const entries of old.drafts.values()) for (const { attachment, previewUrl } of entries) {
        forgetOwnerUpload(attachment.id);
        const url = attachment.type === "image" ? attachment.previewUrl : previewUrl;
        if (url) URL.revokeObjectURL(url);
      }
      notify();
    });
    held = { drafts: new Map(), uninstallHost: () => { stop?.(); uninstall(); } };
    draftsByClient.set(client, held);
  }
  return held;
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

function adoptPersistedDraft(client: HostClient, key: string, entries: ReadonlyArray<ComposerAttachmentDraftEntry>): void {
  ensureHeld(client).drafts.set(key, entries);
  setUpdateDraftBlocker("unsent-attachments", draftsByClient.size > 0);
  notify();
}

function removePersistedDraft(client: HostClient, key: string): boolean {
  const removed = removeHeldDraft(client, key);
  setUpdateDraftBlocker("unsent-attachments", draftsByClient.size > 0);
  if (removed) notify();
  return removed;
}

function hydrate(client: HostClient, key: string): void {
  // An attachment added before the restart read returns could not have been a deliberate removal of the restored
  // files: the persistence side merges it with them. An empty write is a clear/send and still wins outright.
  void hydratePersistedDraft(persistenceHost, client, key);
}

export function readComposerAttachmentDraft(client: HostClient, key: string): ReadonlyArray<ComposerAttachmentDraftEntry> {
  if (client.getSnapshot?.().accessRefused || client.getSnapshot?.().intentionallyClosed) return EMPTY;
  knownClients.add(client);
  const entries = draftsByClient.get(client)?.drafts.get(key);
  if (entries === undefined) hydrate(client, key);
  return entries ?? EMPTY;
}

export function writeComposerAttachmentDraft(
  client: HostClient,
  key: string,
  entries: ReadonlyArray<ComposerAttachmentDraftEntry>,
): void {
  if (client.getSnapshot?.().accessRefused || client.getSnapshot?.().intentionallyClosed) return;
  knownClients.add(client);
  let removed = false;
  if (entries.length === 0) {
    removed = removeHeldDraft(client, key);
  } else {
    ensureHeld(client).drafts.set(key, entries);
  }
  persistDraft(client, key, entries);
  setUpdateDraftBlocker("unsent-attachments", draftsByClient.size > 0);
  if (entries.length === 0 && !removed) return;
  notify();
}

/** Files staged under a client nobody was confirmed for go to the window's next client, after the ones its draft has. */
registerTypedCarrier((from) => {
  const left = [...(draftsByClient.get(from)?.drafts ?? [])];
  return (to) => {
    for (const [key, entries] of left) {
      const [draftKey, threadId, machineNodeId] = JSON.parse(key) as [string | null, string | null, string | null];
      const nextKey = composerAttachmentDraftKey(draftKey, threadId, machineNodeId, hostDraftScope(to));
      // The read starts bringing back what is on disk, and that joins these (composerDraftIdb.ts mergeRestoredEntries).
      const earlier = readComposerAttachmentDraft(to, nextKey);
      const files = copyDraftEntries(entries);
      if (files.length === 0) continue;
      writeComposerAttachmentDraft(to, nextKey, [...earlier, ...files]);
      restartRecoveredUploads(nextKey, files);
    }
  };
});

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

/**
 * Tests: a test's staged uploads would otherwise keep running into the next test's host client. The one export also
 * waits for persistence and can simulate process teardown (`releaseUploads: false`) without dropping the host's copy.
 */
export async function __releaseComposerAttachmentDraftsForTests(options?: {
  readonly releaseUploads?: boolean;
  readonly clearPersistence?: boolean;
}): Promise<void> {
  await flushDraftPersistence();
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
  knownClients.clear();
  setUpdateDraftBlocker("unsent-attachments", false);
  resetDraftPersistenceForTests();
  if (options?.clearPersistence !== false) await clearDraftPersistence();
  notify();
}
