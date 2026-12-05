import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { videoMimeType } from "@goat/shared/video";
import { ATTACHMENT_FILE_MAX_BYTES, ATTACHMENT_IMAGE_MAX_BYTES, ATTACHMENTS_PER_INPUT_MAX, ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX, type ChatAttachmentInput, type MachineRef } from "@goat2/contracts-rs";
import type { DesktopSnapShotContext } from "../../../env.d.ts";
import { snapShotResultToFile, type SnapShotCaptureSuccess } from "../../../desktop/snapShot.ts";
import { useClient, useHostSelector } from "../../../host/HostProvider.tsx";
import { newId } from "../../../host/client.ts";
import { readAttachmentUpload, releaseAttachmentUpload, retryAttachmentUpload, startAttachmentUpload, useAttachmentUploadStore } from "../../lib/attachmentUploadQueue";
import { isHeicImageFile, prepareImageForAttachment } from "../../lib/imageCompression";
import type { ComposerFileAttachment, ComposerImageAttachment } from "../../composerDraftStore";
import { attachmentUploadAvailable, subscribeAttachmentUploadAvailability } from "../state/attachments";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { installTimelineHost } from "./timeline/hostItems";

/** `preparing`: an image being fitted to 2000 px and compressed under the image limit before its upload starts. */
type FileEntry = { attachment: ComposerImageAttachment | ComposerFileAttachment; previewUrl?: string; error?: string; snapShotContext?: DesktopSnapShotContext; preparing?: boolean };
export type ComposerUploadItem = { id: string; type: "image" | "file"; name: string; mimeType: string; sizeBytes: number; previewUrl?: string; status: "uploading" | "ready" | "failed"; progress?: number; reason?: string; retryable?: boolean; snapShotContext?: DesktopSnapShotContext };
export type ComposerUploads = { available: boolean; add: (files: File[]) => void; addSnapShot?: (result: SnapShotCaptureSuccess) => void; remove: (id: string) => void; retry: (id: string) => void; clearSent: (sentAttachmentIds?: ReadonlyArray<string>) => void; items: ComposerUploadItem[]; attachments: ChatAttachmentInput[]; pending: boolean; hasFailed: boolean };

const imageTypes = new Set(["image/gif", "image/jpeg", "image/png", "image/webp"]);
const imageExtensions: Record<string, string> = { gif: "image/gif", jpeg: "image/jpeg", jpg: "image/jpeg", png: "image/png", webp: "image/webp" };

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

export function useComposerAttachmentUploads({ threadId, machine = null }: { threadId: string | null; machine?: MachineRef | null | undefined }): ComposerUploads {
  const client = useClient();
  const connected = useHostSelector((snapshot) => snapshot.connection === "open", Object.is);
  const allowed = useSyncExternalStore(subscribeAttachmentUploadAvailability, () => attachmentUploadAvailable(client), () => true);
  const transport = client.uploadHttpBase !== null;
  const available = connected && transport && allowed;
  const [entries, setEntries] = useState<FileEntry[]>([]);
  const entriesRef = useRef(entries);
  const owner = useRef({ client, threadId });
  entriesRef.current = entries;
  const visibleEntries = owner.current.client === client && owner.current.threadId === threadId ? entries : [];
  const uploadStates = useAttachmentUploadStore((state) => state.uploadsByImageId);

  useEffect(() => installTimelineHost(client), [client]);
  useEffect(() => () => {
    for (const entry of entriesRef.current) {
      releaseAttachmentUpload(entry.attachment.id, GOAT2_ENVIRONMENT_ID);
      if (entry.attachment.type === "image") URL.revokeObjectURL(entry.attachment.previewUrl);
      else if (entry.previewUrl) URL.revokeObjectURL(entry.previewUrl);
    }
    entriesRef.current = [];
  }, [client, threadId]);
  useEffect(() => { owner.current = { client, threadId }; setEntries([]); }, [client, threadId]);

  const appendFiles = (files: File[], snapShotContext?: DesktopSnapShotContext) => {
    const added: FileEntry[] = [];
    const toPrepare: Array<{ id: string; file: File }> = [];
    const existing = entriesRef.current.filter((entry) => !entry.error);
    let count = existing.length;
    // A preparing image will be at most the image limit once compressed (GOAT 1 accepts images before compressing them).
    const imageSize = (entry: FileEntry) => (entry.preparing ? Math.min(entry.attachment.sizeBytes, ATTACHMENT_IMAGE_MAX_BYTES) : entry.attachment.sizeBytes);
    let imageBytes = existing.reduce((total, entry) => total + (entry.attachment.mimeType.toLowerCase().startsWith("image/") ? imageSize(entry) : 0), 0);
    for (const file of files) {
      const name = file.name || "file";
      let mimeType = file.type.toLowerCase();
      if (!mimeType || mimeType === "application/octet-stream") mimeType = imageExtensions[name.split(".").at(-1)?.toLowerCase() ?? ""] ?? mimeType;
      const imageLike = mimeType.startsWith("image/");
      const prepare = preparable(file, mimeType);
      const image = prepare || (imageLike && mimeType !== "image/svg+xml");
      const id = newId();
      const detectedVideoMime = image ? null : videoMimeType({ mimeType, name });
      const effectiveFileMime = detectedVideoMime ?? (mimeType || "application/octet-stream");
      const entry: FileEntry = image
        ? {
            attachment: { type: "image", id, name, mimeType, sizeBytes: file.size, file, previewUrl: URL.createObjectURL(file) },
            ...(snapShotContext ? { snapShotContext } : {}),
          }
        : {
            attachment: { type: "file", id, name, mimeType: effectiveFileMime, sizeBytes: file.size, file },
            ...(detectedVideoMime && file.size > 0 ? { previewUrl: URL.createObjectURL(file) } : {}),
            ...(snapShotContext ? { snapShotContext } : {}),
          };
      if (image && !prepare && !imageTypes.has(mimeType)) entry.error = `'${name}' is not a supported image type. Attach GIF, HEIC, HEIF, JPEG, PNG, or WebP images.`;
      else if (image && !prepare && file.size > ATTACHMENT_IMAGE_MAX_BYTES) entry.error = `'${name}' is too large to attach, even after compression.`;
      else if (!image && file.size > ATTACHMENT_FILE_MAX_BYTES) entry.error = `'${name}' exceeds the 50 MB attachment limit.`;
      else if (file.size === 0) entry.error = `'${name}' is empty or could not be read.`;
      else if (count >= ATTACHMENTS_PER_INPUT_MAX) entry.error = `You can attach up to ${ATTACHMENTS_PER_INPUT_MAX} files per message.`;
      else if (imageLike && imageBytes + (prepare ? Math.min(file.size, ATTACHMENT_IMAGE_MAX_BYTES) : file.size) > ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX) entry.error = "Images can total at most 80 MB per message.";
      else if (!available) entry.error = "Attachments are unavailable.";
      else {
        count++;
        if (imageLike) imageBytes += prepare ? Math.min(file.size, ATTACHMENT_IMAGE_MAX_BYTES) : file.size;
        if (prepare) {
          entry.preparing = true;
          // The compressor reads the File's own type; a drop with no type is named by its extension, as GOAT 1 does
          // before preparing (useComposerAttachmentIntake.ts:191-192).
          const typed = file.type.toLowerCase() === mimeType ? file : new File([file], name, { type: mimeType, lastModified: file.lastModified });
          toPrepare.push({ id, file: typed });
        } else {
          startAttachmentUpload({ environmentId: GOAT2_ENVIRONMENT_ID, image: entry.attachment, ...uploadTarget(threadId, machine) });
        }
      }
      added.push(entry);
    }
    entriesRef.current = [...entriesRef.current, ...added];
    setEntries(entriesRef.current);
    if (toPrepare.length > 0) void prepareImages(toPrepare);
  };

  /** One image at a time (GOAT 1 compresses sequentially); a tile removed meanwhile is dropped. */
  const prepareImages = async (images: ReadonlyArray<{ id: string; file: File }>) => {
    for (const { id, file } of images) {
      // Removed from the strip while an earlier image was compressing: never decode it (GOAT 1 :265-267).
      if (!entriesRef.current.some((entry) => entry.attachment.id === id && entry.preparing)) continue;
      const result = await prepareImageForAttachment(file, ATTACHMENT_IMAGE_MAX_BYTES).catch(() => ({ ok: false, reason: "unreadable" }) as const);
      const index = entriesRef.current.findIndex(({ attachment }) => attachment.id === id);
      const current = entriesRef.current[index];
      if (!current?.preparing) continue;
      const name = file.name || "image";
      let next: FileEntry;
      if (!result.ok) {
        next = { ...current, preparing: false, error: result.reason === "unreadable" ? `'${name}' could not be read as an image.` : `'${name}' is too large to attach, even after compression.` };
      } else {
        const prepared = result.file;
        if (current.attachment.type === "image") URL.revokeObjectURL(current.attachment.previewUrl);
        const attachment: ComposerImageAttachment = { type: "image", id, name: prepared.name || name, mimeType: prepared.type || current.attachment.mimeType, sizeBytes: prepared.size, file: prepared, previewUrl: URL.createObjectURL(prepared) };
        next = { attachment, ...(current.snapShotContext ? { snapShotContext: current.snapShotContext } : {}) };
        startAttachmentUpload({ environmentId: GOAT2_ENVIRONMENT_ID, image: attachment, ...uploadTarget(threadId, machine) });
      }
      entriesRef.current = entriesRef.current.map((entry, at) => (at === index ? next : entry));
      setEntries(entriesRef.current);
    }
  };

  const add = useCallback((files: File[]) => {
    appendFiles(files);
  }, [threadId, machine, available]);

  const addSnapShot = (result: SnapShotCaptureSuccess) => {
    const file = snapShotResultToFile(result);
    appendFiles([file], result.context);
  };

  const remove = useCallback((id: string) => {
    const found = entriesRef.current.find(({ attachment }) => attachment.id === id);
    if (found) {
      releaseAttachmentUpload(id, GOAT2_ENVIRONMENT_ID);
      if (found.attachment.type === "image") URL.revokeObjectURL(found.attachment.previewUrl);
      else if (found.previewUrl) URL.revokeObjectURL(found.previewUrl);
    }
    entriesRef.current = entriesRef.current.filter(({ attachment }) => attachment.id !== id);
    setEntries(entriesRef.current);
  }, []);
  const retry = (id: string) => {
    const found = entriesRef.current.find(({ attachment }) => attachment.id === id);
    if (!found || found.error || found.preparing) return;
    retryAttachmentUpload({
      environmentId: GOAT2_ENVIRONMENT_ID,
      image: found.attachment,
      ...uploadTarget(threadId, machine),
    });
  };
  const clearSent = (sentAttachmentIds?: ReadonlyArray<string>) => {
    const sentSet = sentAttachmentIds ? new Set(sentAttachmentIds) : null;
    const remaining: FileEntry[] = [];
    for (const entry of entriesRef.current) {
      const state = uploadStates[entry.attachment.id] ?? readAttachmentUpload(entry.attachment.id, GOAT2_ENVIRONMENT_ID);
      const isSent = sentSet === null
        ? !entry.error && state?.status === "ready"
        : !entry.error && state?.status === "ready" && sentSet.has(state.attachmentId);
      if (isSent) {
        if (entry.attachment.type === "image") URL.revokeObjectURL(entry.attachment.previewUrl);
        else if (entry.previewUrl) URL.revokeObjectURL(entry.previewUrl);
      } else {
        remaining.push(entry);
      }
    }
    if (remaining.length === entriesRef.current.length) return;
    entriesRef.current = remaining;
    setEntries(remaining);
  };
  const items: ComposerUploadItem[] = visibleEntries.map(({ attachment, previewUrl, error, snapShotContext, preparing }) => {
    const state = uploadStates[attachment.id] ?? readAttachmentUpload(attachment.id, GOAT2_ENVIRONMENT_ID);
    const status = error ? "failed" : preparing ? "uploading" : state?.status ?? "uploading";
    const resolvedPreviewUrl = attachment.type === "image" ? attachment.previewUrl : previewUrl;
    return { id: attachment.id, type: attachment.type, name: attachment.name, mimeType: attachment.mimeType, sizeBytes: attachment.sizeBytes,
      ...(resolvedPreviewUrl ? { previewUrl: resolvedPreviewUrl } : {}),
      ...(snapShotContext ? { snapShotContext } : {}),
      status,
      ...(error ? { reason: error } : state?.status === "failed" ? { reason: state.reason, retryable: true } : {}),
      ...(state?.status === "uploading" ? { progress: state.progress } : {}) };
  });
  const seen = new Set<string>();
  const attachments: ChatAttachmentInput[] = visibleEntries.flatMap(({ attachment, error }) => {
    const state = uploadStates[attachment.id];
    if (error || state?.status !== "ready" || seen.has(state.attachmentId)) return [];
    seen.add(state.attachmentId);
    return [{ type: attachment.type, id: state.attachmentId, name: attachment.name, mimeType: attachment.mimeType, sizeBytes: attachment.sizeBytes }];
  });
  return { available, add, addSnapShot, remove, retry, clearSent, items, attachments, pending: items.some((item) => item.status === "uploading"), hasFailed: items.some((item) => item.status === "failed") };
}
