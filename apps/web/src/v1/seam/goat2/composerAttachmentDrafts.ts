// goat-si/goat#4259: a composer's staged attachments live here, per host client and draft, so they outlive the composer
// component the way the draft text does (composerDraftStore.ts). Leaving the screen unmounts the composer; the images, their
// previews and their uploads stay until the person removes or sends them. GOAT 1 kept draft images in its module-level
// draft store per thread (apps/web/src/composerDraftStore.ts ComposerThreadDraftState.images @ 916b5ccc1b2).
import type { DesktopSnapShotContext } from "../../../env.d.ts";
import type { ComposerFileAttachment, ComposerImageAttachment } from "../../composerDraftStore";
import { releaseAttachmentUpload } from "../../lib/attachmentUploadQueue";
import { GOAT2_ENVIRONMENT_ID } from "./environment";

/** `preparing`: an image being fitted to 2000 px and compressed under the image limit before its upload starts. */
export type ComposerAttachmentDraftEntry = {
  attachment: ComposerImageAttachment | ComposerFileAttachment;
  previewUrl?: string;
  error?: string;
  snapShotContext?: DesktopSnapShotContext;
  preparing?: boolean;
};

const EMPTY: ReadonlyArray<ComposerAttachmentDraftEntry> = Object.freeze([]);
/** A client is kept only while it has a staged draft (an emptied client is dropped). */
const draftsByClient = new Map<object, Map<string, ReadonlyArray<ComposerAttachmentDraftEntry>>>();
const listeners = new Set<() => void>();

/** One draft per composer draft key and thread: a bot's draft (`bot:<id>`) keeps its uploads apart per thread, as the
 * uploads are minted for that thread. */
export function composerAttachmentDraftKey(draftKey: string | null, threadId: string | null): string {
  return JSON.stringify([draftKey, threadId]);
}

export function readComposerAttachmentDraft(client: object, key: string): ReadonlyArray<ComposerAttachmentDraftEntry> {
  return draftsByClient.get(client)?.get(key) ?? EMPTY;
}

export function writeComposerAttachmentDraft(
  client: object,
  key: string,
  entries: ReadonlyArray<ComposerAttachmentDraftEntry>,
): void {
  let drafts = draftsByClient.get(client);
  if (!drafts) {
    if (entries.length === 0) return;
    drafts = new Map();
    draftsByClient.set(client, drafts);
  }
  if (entries.length === 0) {
    if (!drafts.delete(key)) return;
    if (drafts.size === 0) draftsByClient.delete(client);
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
  for (const drafts of draftsByClient.values()) {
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
