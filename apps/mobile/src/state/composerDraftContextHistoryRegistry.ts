import type { EnvironmentId } from "@goat/contracts";

export interface RetainedComposerDraftAttachment {
  readonly id: string;
  readonly uploadEnvironmentId?: EnvironmentId | undefined;
  readonly uploadedAttachmentId?: string | undefined;
}

export type ComposerDraftContextHistoryFiles<T extends RetainedComposerDraftAttachment> = Map<
  string,
  { attachment: T; release: () => void }
>;

// A native cut leaves its file only in undo history; a paste must still find it there.
const contextHistoryFiles = new Set<
  ComposerDraftContextHistoryFiles<RetainedComposerDraftAttachment>
>();

export function registerHistoryFiles<T extends RetainedComposerDraftAttachment>(
  files: ComposerDraftContextHistoryFiles<T>,
): void {
  contextHistoryFiles.add(
    files as unknown as ComposerDraftContextHistoryFiles<RetainedComposerDraftAttachment>,
  );
}

export function unregisterHistoryFiles<T extends RetainedComposerDraftAttachment>(
  files: ComposerDraftContextHistoryFiles<T>,
): void {
  contextHistoryFiles.delete(
    files as unknown as ComposerDraftContextHistoryFiles<RetainedComposerDraftAttachment>,
  );
}

export function findHistoryAttachment<T extends RetainedComposerDraftAttachment>(
  environmentId: EnvironmentId,
  id: string,
): T | undefined {
  for (const files of contextHistoryFiles) {
    for (const { attachment } of files.values()) {
      if (
        attachment.id === id ||
        (attachment.uploadEnvironmentId === environmentId && attachment.uploadedAttachmentId === id)
      )
        return attachment as T;
    }
  }
  return undefined;
}
