// goat-si/goat#4259: a composer's staged attachments live here, per host client and draft, so they outlive the composer
// component the way the draft text does (composerDraftStore.ts). Leaving the screen unmounts the composer; the images, their
// previews and their uploads stay until the person removes or sends them. GOAT 1 kept draft images in its module-level
// draft store per thread (apps/web/src/composerDraftStore.ts ComposerThreadDraftState.images @ 916b5ccc1b2).
import type { DesktopSnapShotContext } from "../../../env.d.ts";
import type { HostClient } from "../../../host/client.ts";
import type { ComposerFileAttachment, ComposerImageAttachment } from "../../composerDraftStore";
import { releaseAttachmentUpload } from "../../lib/attachmentUploadQueue";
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
const listeners = new Set<() => void>();

/** One draft per composer draft key and thread (with the machine a remote thread runs on): a bot's draft (`bot:<id>`)
 * keeps its uploads apart per thread, as the uploads are minted for that thread. */
export function composerAttachmentDraftKey(draftKey: string | null, threadId: string | null, machineNodeId: string | null = null): string {
  return JSON.stringify([draftKey, threadId, machineNodeId]);
}

export function readComposerAttachmentDraft(client: HostClient, key: string): ReadonlyArray<ComposerAttachmentDraftEntry> {
  return draftsByClient.get(client)?.drafts.get(key) ?? EMPTY;
}

export function writeComposerAttachmentDraft(
  client: HostClient,
  key: string,
  entries: ReadonlyArray<ComposerAttachmentDraftEntry>,
): void {
  let held = draftsByClient.get(client);
  if (!held) {
    if (entries.length === 0) return;
    held = { drafts: new Map(), uninstallHost: installTimelineHost(client) };
    draftsByClient.set(client, held);
  }
  const { drafts } = held;
  if (entries.length === 0) {
    if (!drafts.delete(key)) return;
    if (drafts.size === 0) {
      draftsByClient.delete(client);
      held.uninstallHost();
    }
  } else {
    drafts.set(key, entries);
  }
  for (const listener of listeners) listener();
}

export function subscribeComposerAttachmentDrafts(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Tests: a test's staged uploads would otherwise keep running into the next test's host client. */
export function __releaseComposerAttachmentDraftsForTests(): void {
  for (const { drafts, uninstallHost } of draftsByClient.values()) {
    uninstallHost();
    for (const entries of drafts.values()) {
      for (const entry of entries) {
        releaseAttachmentUpload(entry.attachment.id, GOAT2_ENVIRONMENT_ID);
        if (entry.attachment.type === "image") URL.revokeObjectURL(entry.attachment.previewUrl);
        else if (entry.previewUrl) URL.revokeObjectURL(entry.previewUrl);
      }
    }
  }
  draftsByClient.clear();
  for (const listener of listeners) listener();
}
