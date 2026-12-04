import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { ThreadId } from "@goat/contracts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ATTACHMENT_FILE_MAX_BYTES, ATTACHMENT_IMAGE_MAX_BYTES, ATTACHMENTS_PER_INPUT_MAX, ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX, type ChatAttachmentInput, type MachineRef } from "@goat2/contracts-rs";
import type { DesktopSnapShotContext } from "../../../env.d.ts";
import { snapShotResultToFile, type SnapShotCaptureSuccess } from "../../../desktop/snapShot.ts";
import { useClient, useHostSelector } from "../../../host/HostProvider.tsx";
import { newId } from "../../../host/client.ts";
import { webT } from "../../../i18n/index.ts";
import { readAttachmentUpload, releaseAttachmentUpload, retryAttachmentUpload, startAttachmentUpload, useAttachmentUploadStore } from "../../lib/attachmentUploadQueue";
import type { ComposerFileAttachment, ComposerImageAttachment } from "../../composerDraftStore";
import { attachmentUploadAvailable, subscribeAttachmentUploadAvailability } from "../state/attachments";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { installTimelineHost } from "./timeline/hostItems";

type FileEntry = { attachment: ComposerImageAttachment | ComposerFileAttachment; error?: string; snapShotContext?: DesktopSnapShotContext };
export type ComposerUploadItem = { id: string; type: "image" | "file"; name: string; mimeType: string; sizeBytes: number; previewUrl?: string; status: "uploading" | "ready" | "failed"; progress?: number; reason?: string; retryable?: boolean; snapShotContext?: DesktopSnapShotContext };
/** unavailableReason: why attaching is off when the person can do nothing about it here (a thread on another machine). */
export type ComposerUploads = { available: boolean; unavailableReason?: string | null; add: (files: File[]) => void; addSnapShot?: (result: SnapShotCaptureSuccess) => void; remove: (id: string) => void; retry: (id: string) => void; clearSent: (sentAttachmentIds?: ReadonlyArray<string>) => void; items: ComposerUploadItem[]; attachments: ChatAttachmentInput[]; pending: boolean; hasFailed: boolean };

const imageTypes = new Set(["image/gif", "image/jpeg", "image/png", "image/webp"]);
const imageExtensions: Record<string, string> = { gif: "image/gif", jpeg: "image/jpeg", jpg: "image/jpeg", png: "image/png", webp: "image/webp" };

/**
 * A thread on another machine (machine set) takes no attachments yet: uploads go to this host, which does not know the
 * remote thread (create_attachment_upload_url answers thread_not_found) and does not forward upload bytes to the peer
 * with send_input (crates/goat2-host-core/src/mcp/remote_dispatch.rs ui_thread_control). The composer says so up front.
 */
export const remoteAttachmentsUnavailable = (machine: MachineRef) => webT("composer.attachments.remoteUnavailable", { machine: machine.name || machine.nodeId });

export function useComposerAttachmentUploads({ threadId, machine = null }: { threadId: string | null; machine?: MachineRef | null | undefined }): ComposerUploads {
  const client = useClient();
  const connected = useHostSelector((snapshot) => snapshot.connection === "open", Object.is);
  const allowed = useSyncExternalStore(subscribeAttachmentUploadAvailability, () => attachmentUploadAvailable(client), () => true);
  const transport = client.uploadHttpBase !== null;
  const unavailableReason = machine ? remoteAttachmentsUnavailable(machine) : null;
  const available = connected && transport && allowed && unavailableReason === null;
  const [entries, setEntries] = useState<FileEntry[]>([]);
  const entriesRef = useRef(entries);
  const owner = useRef({ client, threadId });
  entriesRef.current = entries;
  const visibleEntries = owner.current.client === client && owner.current.threadId === threadId ? entries : [];
  const uploadStates = useAttachmentUploadStore((state) => state.uploadsByImageId);

  useEffect(() => installTimelineHost(client), [client]);
  useEffect(() => () => {
    for (const { attachment } of entriesRef.current) {
      releaseAttachmentUpload(attachment.id, GOAT2_ENVIRONMENT_ID);
      if (attachment.type === "image") URL.revokeObjectURL(attachment.previewUrl);
    }
    entriesRef.current = [];
  }, [client, threadId]);
  useEffect(() => { owner.current = { client, threadId }; setEntries([]); }, [client, threadId]);

  const appendFiles = (files: File[], snapShotContext?: DesktopSnapShotContext) => {
    const added: FileEntry[] = [];
    const existing = entriesRef.current.filter((entry) => !entry.error);
    let count = existing.length;
    let imageBytes = existing.reduce((total, entry) => total + (entry.attachment.mimeType.toLowerCase().startsWith("image/") ? entry.attachment.sizeBytes : 0), 0);
    for (const file of files) {
      const name = file.name || "file";
      let mimeType = file.type.toLowerCase();
      if (!mimeType || mimeType === "application/octet-stream") mimeType = imageExtensions[name.split(".").at(-1)?.toLowerCase() ?? ""] ?? mimeType;
      const imageLike = mimeType.startsWith("image/");
      const image = imageLike && mimeType !== "image/svg+xml";
      const id = newId();
      const entry: FileEntry = image
        ? {
            attachment: { type: "image", id, name, mimeType, sizeBytes: file.size, file, previewUrl: URL.createObjectURL(file) },
            ...(snapShotContext ? { snapShotContext } : {}),
          }
        : {
            attachment: { type: "file", id, name, mimeType: mimeType || "application/octet-stream", sizeBytes: file.size, file },
            ...(snapShotContext ? { snapShotContext } : {}),
          };
      if (image && !imageTypes.has(mimeType)) entry.error = `'${name}' is not a supported image type. Attach GIF, HEIC, HEIF, JPEG, PNG, or WebP images.`;
      else if (image && file.size > ATTACHMENT_IMAGE_MAX_BYTES) entry.error = `'${name}' is too large to attach, even after compression.`;
      else if (!image && file.size > ATTACHMENT_FILE_MAX_BYTES) entry.error = `'${name}' exceeds the 50 MB attachment limit.`;
      else if (file.size === 0) entry.error = `'${name}' is empty or could not be read.`;
      else if (count >= ATTACHMENTS_PER_INPUT_MAX) entry.error = `You can attach up to ${ATTACHMENTS_PER_INPUT_MAX} files per message.`;
      else if (imageLike && imageBytes + file.size > ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX) entry.error = "Images can total at most 80 MB per message.";
      else if (!available) entry.error = unavailableReason ?? "Attachments are unavailable.";
      else {
        count++;
        if (imageLike) imageBytes += file.size;
        startAttachmentUpload({ environmentId: GOAT2_ENVIRONMENT_ID, image: entry.attachment, ...(threadId ? { draftTarget: scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) } : {}) });
      }
      added.push(entry);
    }
    entriesRef.current = [...entriesRef.current, ...added];
    setEntries(entriesRef.current);
  };

  const add = useCallback((files: File[]) => {
    appendFiles(files);
  }, [threadId, available]);

  const addSnapShot = (result: SnapShotCaptureSuccess) => {
    const file = snapShotResultToFile(result);
    appendFiles([file], result.context);
  };

  const remove = useCallback((id: string) => {
    const found = entriesRef.current.find(({ attachment }) => attachment.id === id);
    if (found) {
      releaseAttachmentUpload(id, GOAT2_ENVIRONMENT_ID);
      if (found.attachment.type === "image") URL.revokeObjectURL(found.attachment.previewUrl);
    }
    entriesRef.current = entriesRef.current.filter(({ attachment }) => attachment.id !== id);
    setEntries(entriesRef.current);
  }, []);
  const retry = (id: string) => {
    const found = entriesRef.current.find(({ attachment }) => attachment.id === id);
    if (!found || found.error) return;
    retryAttachmentUpload({
      environmentId: GOAT2_ENVIRONMENT_ID,
      image: found.attachment,
      ...(threadId ? { draftTarget: scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) } : {}),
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
      } else {
        remaining.push(entry);
      }
    }
    if (remaining.length === entriesRef.current.length) return;
    entriesRef.current = remaining;
    setEntries(remaining);
  };
  const items: ComposerUploadItem[] = visibleEntries.map(({ attachment, error, snapShotContext }) => {
    const state = uploadStates[attachment.id] ?? readAttachmentUpload(attachment.id, GOAT2_ENVIRONMENT_ID);
    const status = error ? "failed" : state?.status ?? "uploading";
    return { id: attachment.id, type: attachment.type, name: attachment.name, mimeType: attachment.mimeType, sizeBytes: attachment.sizeBytes,
      ...(attachment.type === "image" ? { previewUrl: attachment.previewUrl } : {}),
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
  return { available, unavailableReason, add, addSnapShot, remove, retry, clearSent, items, attachments, pending: items.some((item) => item.status === "uploading"), hasFailed: items.some((item) => item.status === "failed") };
}
