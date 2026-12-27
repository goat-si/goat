import { useEffect, useState, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import {
  composerAttachmentDedupKeys,
  deduplicateAttachmentBatch,
} from "@goat2/client";
import { useRenderPhase } from "./lib/renderPhase.ts";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { videoMimeType } from "./composer/videoMime";
import {
  ATTACHMENT_FILE_MAX_BYTES,
  ATTACHMENT_IMAGE_MAX_BYTES,
  ATTACHMENTS_PER_INPUT_MAX,
  ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX,
  type ChatAttachmentInput,
  type MachineRef,
} from "@goat2/contracts-rs";
import type { DesktopSnapShotContext } from "./env.d.ts";
import { snapShotResultToFile, type SnapShotCaptureSuccess } from "./desktop/snapShot.ts";
import { useClient, useHostSelector } from "./host/HostProvider.tsx";
import { newId } from "./host/client.ts";
import { hostDraftScope } from "./host/hostIdentity.ts";
import "./i18n/groups/composerView.ts";
import { webT } from "./i18n/index.ts";
import { toastManager } from "./components/ui/toast";
import {
  readAttachmentUpload,
  releaseDraftAttachment,
  retryAttachmentUpload,
  startAttachmentUpload,
  useAttachmentUploadStore,
} from "./lib/attachmentUploadQueue";
import { isHeicImageFile } from "./lib/heicImage";
import { imageCompression } from "./deferredImageCompression.ts";
import type { ComposerImageAttachment } from "./composerDraftStore";
import { attachmentUploadAvailable, subscribeAttachmentUploadAvailability } from "./state/attachments";
import {
  beginComposerAttachmentSend,
  composerAttachmentDraftKey,
  composerAttachmentSendInFlight,
  readComposerAttachmentDraft,
  subscribeComposerAttachmentDrafts,
  writeComposerAttachmentDraft,
  type ComposerAttachmentDraftEntry,
} from "./composerAttachmentDrafts";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { installTimelineHost } from "./timeline/hostItems";

type FileEntry = ComposerAttachmentDraftEntry;
export type ComposerUploadItem = {
  id: string;
  type: "image" | "file";
  name: string;
  mimeType: string;
  sizeBytes: number;
  previewUrl?: string;
  status: "uploading" | "ready" | "failed";
  progress?: number;
  reason?: string;
  retryable?: boolean;
  snapShotContext?: DesktopSnapShotContext;
  pasteChipId?: string;
};
export type ComposerUploads = {
  available: boolean;
  add: (files: File[]) => void;
  addSnapShot?: (result: SnapShotCaptureSuccess) => void;
  addPastedText?: (input: {
    readonly pasteChipId: string;
    readonly fileName: string;
    readonly text: string;
  }) => string | null;
  remove: (id: string) => void;
  removeByPasteChipId?: (pasteChipId: string) => void;
  retry: (id: string) => void;
  /**
   * Drops what a send took. Uploads it sent go locally only (the host owns them now); the uploads of the sent pasted-text
   * chips that went inline instead (failed, not sent) are released.
   */
  clearSent: (sentAttachmentIds?: ReadonlyArray<string>, sentPasteChipIds?: ReadonlyArray<string>) => void;
  readyPasteChipIdsFor?: (sentAttachments: ReadonlyArray<ChatAttachmentInput>) => ReadonlySet<string>;
  items: ComposerUploadItem[];
  attachments: ChatAttachmentInput[];
  pending: boolean;
  /** A failure that blocks sending. A failed pasted-text upload does not: its chip is sent inline (largePaste.ts). */
  hasFailed: boolean;
  /**
   * True while a send from this draft is in flight, started here or by a composer that unmounted meanwhile: its message
   * may already name a staged upload, so none is let go and no second send starts until it settles (#5628).
   */
  sendInFlight?: boolean;
  /** Starts a send from this draft: the function that ends it, or null while another send from the draft is in flight. */
  beginSend?: () => (() => void) | null;
};

const imageTypes = new Set(["image/gif", "image/jpeg", "image/png", "image/webp"]);
const imageExtensions: Record<string, string> = {
  gif: "image/gif",
  jpeg: "image/jpeg",
  jpg: "image/jpeg",
  png: "image/png",
  webp: "image/webp",
};

/**
 * Every image is prepared before upload as GOAT 1 does (useComposerAttachmentIntake.ts:262-285 @ 916b5ccc1b2): fitted to
 * 2000 px on its longest side (Anthropic refuses larger images once a request holds more than 20, so one Retina
 * screenshot would break later turns, client-runtime imageAttachmentSize.ts) and re-encoded under the image limit; HEIC
 * becomes JPEG. Other image types keep the unsupported-type refusal below.
 */
const preparable = (file: File, mimeType: string) => imageTypes.has(mimeType) || isHeicImageFile(file);

/**
 * The thread an upload is minted for. A thread on another machine (machine set) is not on this host, so its files are
 * minted as drafts here (as a new thread's are); when the message is sent, this host carries their bytes to the
 * thread's machine before the send (crates/goat2-host-core/src/mcp/remote_attachments.rs), and the machine names its own
 * copies in the message. An owner too old to take them refuses that send with its reason, and the files stay here.
 */
const uploadTarget = (threadId: string | null, machine: MachineRef | null) =>
  threadId && !machine ? { draftTarget: scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) } : {};

function entryDedupKeys(entry: FileEntry): string[] {
  const file = entry.attachment.file;
  return composerAttachmentDedupKeys({
    type: entry.attachment.type,
    name: entry.attachment.name,
    mimeType: entry.attachment.mimeType,
    sizeBytes: entry.attachment.sizeBytes,
    lastModified: file && file.lastModified > 0 ? file.lastModified : undefined,
    contentHash: entry.contentHash,
  });
}

function incomingFileDedupKeys(
  file: File,
  type: "image" | "file",
  name: string,
  mimeType: string,
  contentHash?: string,
): string[] {
  return composerAttachmentDedupKeys({
    type,
    name,
    mimeType,
    sizeBytes: file.size,
    lastModified: file.lastModified > 0 ? file.lastModified : undefined,
    contentHash,
  });
}

function sameUploadItem(a: ComposerUploadItem, b: ComposerUploadItem | undefined): boolean {
  if (b === undefined) return false;
  const left: Readonly<Record<string, unknown>> = a;
  const right: Readonly<Record<string, unknown>> = b;
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length && keys.every((key) => Object.is(left[key], right[key]));
}

/** One composer's items: returns the array it returned last while every item still has the same fields. */
function createItemsSharer(): (next: ComposerUploadItem[]) => ComposerUploadItem[] {
  let previous: ComposerUploadItem[] = [];
  return (next) => {
    if (next.length === previous.length && next.every((item, index) => sameUploadItem(item, previous[index]))) return previous;
    previous = next;
    return next;
  };
}

/**
 * `draftKey` is the key the composer keeps its text under (composerDraftStore.ts) when it is not the thread's own. Staged files
 * are kept with the draft, so leaving the screen and coming back finds them as it finds the text (#4259).
 */
export function useComposerAttachmentUploads({
  threadId,
  machine = null,
  draftKey = null,
  anyThread = false,
}: {
  threadId: string | null;
  machine?: MachineRef | null | undefined;
  draftKey?: string | null | undefined;
  /** The message may go to another thread than `threadId` (a bot picked as its recipient): files are minted unbound, as a
   * new thread's are, and the host binds them to the thread that takes the message. */
  anyThread?: boolean;
}): ComposerUploads {
  const client = useClient();
  const connected = useHostSelector((snapshot) => snapshot.connection === "open", Object.is);
  const allowed = useSyncExternalStore(
    subscribeAttachmentUploadAvailability,
    () => attachmentUploadAvailable(client),
    () => true,
  );
  // The client's upload address follows its transport: subscribed to the client, so a transport swap re-renders.
  const readTransport = () => client.uploadHttpBase !== null;
  const transport = useSyncExternalStore(client.subscribe, readTransport, readTransport);
  const available = connected && transport && allowed;
  // The draft's entries live in a module store, not in this component: unmounting the composer (another screen opened)
  // keeps the files, their previews and their uploads; only remove and send let them go (#4259).
  const key = composerAttachmentDraftKey(draftKey, threadId, machine?.nodeId ?? null, hostDraftScope(client));
  const read = () => readComposerAttachmentDraft(client, key);
  const write = (next: ReadonlyArray<FileEntry>) => writeComposerAttachmentDraft(client, key, next);
  const entries = useSyncExternalStore(subscribeComposerAttachmentDrafts, read, read);
  const readSending = () => composerAttachmentSendInFlight(client, key);
  const sendInFlight = useSyncExternalStore(subscribeComposerAttachmentDrafts, readSending, readSending);
  // Upload states of this draft's attachments only: progress of uploads in other composers does not re-render this one.
  // An attachment the draft gained after this render falls back to readAttachmentUpload below, as a missing state did.
  const uploadStates = useAttachmentUploadStore(useShallow((state) =>
    Object.fromEntries(entries.map(({ attachment }) => [attachment.id, state.uploadsByImageId[attachment.id]])),
  ));

  useEffect(() => installTimelineHost(client), [client]);

  const appendFiles = (
    files: File[],
    options?: {
      readonly snapShotContext?: DesktopSnapShotContext | undefined;
      readonly pasteChipId?: string | undefined;
      readonly contentHash?: string | undefined;
    },
  ): string | null => {
    if (client.getSnapshot().intentionallyClosed || client.getSnapshot().accessRefused) return null;
    const added: FileEntry[] = [];
    const toPrepare: Array<{ id: string; file: File }> = [];
    const currentEntries = read();
    const existing = currentEntries.filter((entry) => !entry.error);

    const candidates = files.map((file) => {
      const name = file.name || "file";
      let mimeType = file.type.toLowerCase();
      if (!mimeType || mimeType === "application/octet-stream") {
        mimeType = imageExtensions[name.split(".").at(-1)?.toLowerCase() ?? ""] ?? mimeType;
      }
      const imageLike = mimeType.startsWith("image/");
      const prepare = preparable(file, mimeType);
      const image = prepare || (imageLike && mimeType !== "image/svg+xml");
      const detectedVideoMime = image ? null : videoMimeType({ mimeType, name });
      const effectiveFileMime = detectedVideoMime ?? (mimeType || "application/octet-stream");
      const type: "image" | "file" = image ? "image" : "file";
      return {
        file,
        name,
        mimeType,
        imageLike,
        prepare,
        image,
        detectedVideoMime,
        effectiveFileMime,
        type,
        keys: incomingFileDedupKeys(
          file,
          type,
          name,
          image ? mimeType : effectiveFileMime,
          options?.contentHash,
        ),
      };
    });

    const { accepted, duplicates } = deduplicateAttachmentBatch(
      existing,
      candidates,
      (item) => item.keys,
      entryDedupKeys,
    );
    if (duplicates.length > 0 && !options?.pasteChipId) {
      const firstDuplicate = duplicates[0];
      if (firstDuplicate) {
        toastManager.add({
          type: "info",
          title: webT("composer.attachmentDuplicate", { name: firstDuplicate.name }),
        });
      }
    }
    if (accepted.length === 0) return null;

    let count = existing.length;
    // A preparing image will be at most the image limit once compressed (GOAT 1 accepts images before compressing them).
    const imageSize = (entry: FileEntry) =>
      entry.preparing
        ? Math.min(entry.attachment.sizeBytes, ATTACHMENT_IMAGE_MAX_BYTES)
        : entry.attachment.sizeBytes;
    let imageBytes = existing.reduce(
      (total, entry) =>
        total + (entry.attachment.mimeType.toLowerCase().startsWith("image/") ? imageSize(entry) : 0),
      0,
    );
    let firstId: string | null = null;
    for (const candidate of accepted) {
      const { file, name, mimeType, imageLike, prepare, image, detectedVideoMime, effectiveFileMime } =
        candidate;
      const id = newId();
      if (firstId === null) firstId = id;
      const entry: FileEntry = image
        ? {
            attachment: {
              type: "image",
              id,
              name,
              mimeType,
              sizeBytes: file.size,
              file,
              previewUrl: URL.createObjectURL(file),
            },
            ...(options?.snapShotContext ? { snapShotContext: options.snapShotContext } : {}),
            ...(options?.contentHash ? { contentHash: options.contentHash } : {}),
          }
        : {
            attachment: {
              type: "file",
              id,
              name,
              mimeType: effectiveFileMime,
              sizeBytes: file.size,
              file,
            },
            ...(detectedVideoMime && file.size > 0 ? { previewUrl: URL.createObjectURL(file) } : {}),
            ...(options?.snapShotContext ? { snapShotContext: options.snapShotContext } : {}),
            ...(options?.pasteChipId ? { pasteChipId: options.pasteChipId } : {}),
            ...(options?.contentHash ? { contentHash: options.contentHash } : {}),
          };
      if (image && !prepare && !imageTypes.has(mimeType)) {
        entry.error = webT("composerView.attachImageType", { name });
      } else if (image && !prepare && file.size > ATTACHMENT_IMAGE_MAX_BYTES) {
        entry.error = webT("composerView.attachImageTooLarge", { name });
      } else if (!image && file.size > ATTACHMENT_FILE_MAX_BYTES) {
        entry.error = webT("composerView.attachFileTooLarge", { name });
      } else if (file.size === 0) {
        entry.error = webT("composerView.attachEmpty", { name });
      } else if (count >= ATTACHMENTS_PER_INPUT_MAX) {
        entry.error = webT("composerView.attachMaxFiles", { count: ATTACHMENTS_PER_INPUT_MAX });
      } else if (
        imageLike &&
        imageBytes + (prepare ? Math.min(file.size, ATTACHMENT_IMAGE_MAX_BYTES) : file.size) >
          ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX
      ) {
        entry.error = webT("composerView.attachImagesTotal");
      } else if (!available) {
        entry.error = webT("composerView.attachUnavailable");
      } else {
        count++;
        if (imageLike) {
          imageBytes += prepare ? Math.min(file.size, ATTACHMENT_IMAGE_MAX_BYTES) : file.size;
        }
        if (prepare) {
          entry.preparing = true;
          // The compressor reads the File's own type; a drop with no type is named by its extension, as GOAT 1 does
          // before preparing (useComposerAttachmentIntake.ts:191-192).
          const typed =
            file.type.toLowerCase() === mimeType
              ? file
              : new File([file], name, { type: mimeType, lastModified: file.lastModified });
          toPrepare.push({ id, file: typed });
        } else {
          startAttachmentUpload({
            environmentId: GOAT2_ENVIRONMENT_ID,
            image: entry.attachment,
            ...uploadTarget(anyThread ? null : threadId, machine),
          });
        }
      }
      added.push(entry);
    }
    write([...currentEntries, ...added]);
    if (toPrepare.length > 0) void prepareImages(toPrepare);
    return firstId;
  };

  /** One image at a time (GOAT 1 compresses sequentially); a tile removed meanwhile is dropped. */
  const prepareImages = async (images: ReadonlyArray<{ id: string; file: File }>) => {
    const compressor = await imageCompression.load().catch(() => null);
    for (const { id, file } of images) {
      // Removed from the strip while an earlier image was compressing: never decode it (GOAT 1 :265-267).
      if (!read().some((entry) => entry.attachment.id === id && entry.preparing)) continue;
      const result = compressor === null
        ? ({ ok: false, reason: "not-loaded" } as const)
        : await compressor.prepareImageForAttachment(file, ATTACHMENT_IMAGE_MAX_BYTES).catch(
            () => ({ ok: false, reason: "unreadable" }) as const,
          );
      const latest = read();
      const index = latest.findIndex(({ attachment }) => attachment.id === id);
      const current = latest[index];
      if (!current?.preparing) continue;
      const name = file.name || "image";
      let next: FileEntry;
      if (!result.ok) {
        next = {
          ...current,
          preparing: false,
          ...(result.reason === "not-loaded" ? { compressorMissing: true } : {}),
          error:
            result.reason === "not-loaded"
              ? webT("app.chunkLoadFailed")
              : result.reason === "unreadable"
                ? webT("composerView.attachUnreadableImage", { name })
                : webT("composerView.attachImageTooLarge", { name }),
        };
      } else {
        const prepared = result.file;
        if (current.attachment.type === "image") URL.revokeObjectURL(current.attachment.previewUrl);
        const attachment: ComposerImageAttachment = {
          type: "image",
          id,
          name: prepared.name || name,
          mimeType: prepared.type || current.attachment.mimeType,
          sizeBytes: prepared.size,
          file: prepared,
          previewUrl: URL.createObjectURL(prepared),
        };
        next = {
          attachment,
          ...(current.snapShotContext ? { snapShotContext: current.snapShotContext } : {}),
          ...(current.contentHash ? { contentHash: current.contentHash } : {}),
        };
        startAttachmentUpload({
          environmentId: GOAT2_ENVIRONMENT_ID,
          image: attachment,
          ...uploadTarget(anyThread ? null : threadId, machine),
        });
      }
      write(latest.map((entry, at) => (at === index ? next : entry)));
    }
  };

  // React Compiler keys add and remove on what appendFiles, read and write capture (client, key, threadId, machine,
  // available): the identities the hand-written dependency lists gave them.
  const add = (files: File[]) => {
    appendFiles(files);
  };

  const addSnapShot = (result: SnapShotCaptureSuccess) => {
    const file = snapShotResultToFile(result);
    appendFiles([file], { snapShotContext: result.context });
  };

  const addPastedText = (input: {
    readonly pasteChipId: string;
    readonly fileName: string;
    readonly text: string;
  }): string | null => {
    if (!available) return null;
    // Idempotent per chip: the composer asks again for chips restored from a saved draft (useThreadComposerState).
    const existing = read().find((entry) => entry.pasteChipId === input.pasteChipId);
    if (existing) return existing.attachment.id;
    const file = new File([input.text], input.fileName, { type: "text/plain;charset=utf-8" });
    // No content-hash dedup: chips are already unique by content in their draft, and a match on another chip's entry
    // would leave this chip with no upload (sent inline without saying so). Each chip owns exactly one upload.
    return appendFiles([file], { pasteChipId: input.pasteChipId });
  };

  const remove = (id: string) => {
    const current = read();
    const found = current.find(({ attachment }) => attachment.id === id);
    if (found) {
      releaseDraftAttachment(found.attachment, GOAT2_ENVIRONMENT_ID);
      if (found.attachment.type === "image") URL.revokeObjectURL(found.attachment.previewUrl);
      else if (found.previewUrl) URL.revokeObjectURL(found.previewUrl);
    }
    write(current.filter(({ attachment }) => attachment.id !== id));
  };

  const removeByPasteChipId = (pasteChipId: string) => {
    const current = read();
    const matched = current.filter((entry) => entry.pasteChipId === pasteChipId);
    if (matched.length === 0) return;
    for (const found of matched) {
      releaseDraftAttachment(found.attachment, GOAT2_ENVIRONMENT_ID);
      if (found.attachment.type === "image") URL.revokeObjectURL(found.attachment.previewUrl);
      else if (found.previewUrl) URL.revokeObjectURL(found.previewUrl);
    }
    write(current.filter((entry) => entry.pasteChipId !== pasteChipId));
  };

  const retry = (id: string) => {
    const found = read().find(({ attachment }) => attachment.id === id);
    if (!found || found.preparing) return;
    if (found.compressorMissing && found.attachment.file) {
      const { error: _error, compressorMissing: _missing, ...entry } = found;
      write(read().map((other) => (other === found ? { ...entry, preparing: true } : other)));
      void prepareImages([{ id, file: found.attachment.file }]);
      return;
    }
    if (found.error) return;
    retryAttachmentUpload({
      environmentId: GOAT2_ENVIRONMENT_ID,
      image: found.attachment,
      ...uploadTarget(anyThread ? null : threadId, machine),
    });
  };

  const clearSent = (sentAttachmentIds?: ReadonlyArray<string>, sentPasteChipIds?: ReadonlyArray<string>) => {
    const sentSet = sentAttachmentIds ? new Set(sentAttachmentIds) : null;
    const sentChips = new Set(sentPasteChipIds);
    const remaining: FileEntry[] = [];
    const current = read();
    for (const entry of current) {
      const state =
        uploadStates[entry.attachment.id] ?? readAttachmentUpload(entry.attachment.id, GOAT2_ENVIRONMENT_ID);
      const isSent =
        sentSet === null
          ? !entry.error && state?.status === "ready"
          : !entry.error && state?.status === "ready" && sentSet.has(state.attachmentId);
      if (isSent) {
        if (entry.attachment.type === "image") URL.revokeObjectURL(entry.attachment.previewUrl);
        else if (entry.previewUrl) URL.revokeObjectURL(entry.previewUrl);
      } else if (entry.pasteChipId !== undefined && sentChips.has(entry.pasteChipId)) {
        // Its chip went inline in this send: the upload was never sent, so the host can drop it.
        releaseDraftAttachment(entry.attachment, GOAT2_ENVIRONMENT_ID);
        if (entry.previewUrl) URL.revokeObjectURL(entry.previewUrl);
      } else {
        remaining.push(entry);
      }
    }
    if (remaining.length === current.length) return;
    write(remaining);
  };

  const readyPasteChipIdsFor = (
    sentAttachments: ReadonlyArray<ChatAttachmentInput>,
  ): ReadonlySet<string> => {
    const sentIds = new Set(sentAttachments.map((attachment) => attachment.id));
    const chipIds = new Set<string>();
    if (sentIds.size === 0) return chipIds;
    for (const entry of read()) {
      if (!entry.pasteChipId || entry.error) continue;
      const state =
        uploadStates[entry.attachment.id] ?? readAttachmentUpload(entry.attachment.id, GOAT2_ENVIRONMENT_ID);
      if (state?.status === "ready" && sentIds.has(state.attachmentId)) {
        chipIds.add(entry.pasteChipId);
      }
    }
    return chipIds;
  };

  // The previous array while no item changed: the column re-renders on every streamed delta, and a fresh items array made
  // a fresh uploads value that re-rendered the whole composer each time (Perf-R9, timelineStreamingRenders.browser.test.tsx).
  const [shareItems] = useState(createItemsSharer);
  const items: ComposerUploadItem[] = useRenderPhase(() => shareItems(
    entries.map(({ attachment, previewUrl, error, compressorMissing, snapShotContext, preparing, pasteChipId }) => {
      const state = uploadStates[attachment.id] ?? readAttachmentUpload(attachment.id, GOAT2_ENVIRONMENT_ID);
      const status = error ? "failed" : preparing ? "uploading" : state?.status ?? "uploading";
      const resolvedPreviewUrl = attachment.type === "image" ? attachment.previewUrl : previewUrl;
      return {
        id: attachment.id,
        type: attachment.type,
        name: attachment.name,
        mimeType: attachment.mimeType,
        sizeBytes: attachment.sizeBytes,
        ...(resolvedPreviewUrl ? { previewUrl: resolvedPreviewUrl } : {}),
        ...(snapShotContext ? { snapShotContext } : {}),
        ...(pasteChipId ? { pasteChipId } : {}),
        status,
        ...(error
          ? { reason: error, ...(compressorMissing ? { retryable: true } : {}) }
          : state?.status === "failed"
            ? { reason: state.reason, retryable: true }
            : {}),
        ...(state?.status === "uploading" ? { progress: state.progress } : {}),
      };
    })),
  );

  const seen = new Set<string>();
  const attachments: ChatAttachmentInput[] = entries.flatMap(({ attachment, error }) => {
    const state = uploadStates[attachment.id];
    if (error || state?.status !== "ready" || seen.has(state.attachmentId)) return [];
    seen.add(state.attachmentId);
    return [
      {
        type: attachment.type,
        id: state.attachmentId,
        name: attachment.name,
        mimeType: attachment.mimeType,
        sizeBytes: attachment.sizeBytes,
      },
    ];
  });

  return {
    available,
    add,
    addSnapShot,
    addPastedText,
    remove,
    removeByPasteChipId,
    retry,
    clearSent,
    readyPasteChipIdsFor,
    items,
    attachments,
    pending: items.some((item) => item.status === "uploading"),
    hasFailed: items.some((item) => item.status === "failed" && item.pasteChipId === undefined),
    sendInFlight,
    beginSend: () => beginComposerAttachmentSend(client, key),
  };
}
