import {
  composerAttachmentDedupKeys,
  deduplicateAttachmentBatch,
} from "@goat2/client";
import type { DraftComposerAttachment } from "../lib/composerImages";

export function deduplicateComposerAttachments(
  existing: ReadonlyArray<DraftComposerAttachment>,
  incoming: ReadonlyArray<DraftComposerAttachment>,
): { attachments: DraftComposerAttachment[]; duplicates: DraftComposerAttachment[] } {
  const { accepted, duplicates } = deduplicateAttachmentBatch(existing, incoming, (item) =>
    composerAttachmentDedupKeys({
      type: item.type,
      name: item.name,
      mimeType: item.mimeType,
      sizeBytes: item.sizeBytes,
      fileUri: item.fileUri,
      dataUrl: item.type === "image" ? item.dataUrl : undefined,
      uploadedAttachmentId: item.uploadedAttachmentId,
      uploadEnvironmentId: item.uploadEnvironmentId,
    }),
  );
  return { attachments: accepted, duplicates };
}
