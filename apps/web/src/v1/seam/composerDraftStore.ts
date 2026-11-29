// Seam for v1 apps/web/src/composerDraftStore.ts (goat 916b5ccc1b2), shared by lanes F and P2-M. v1's 4,000-line draft
// store is not carried: GOAT 2 keeps drafts in its own composer. DraftId keeps v1's schema (composerDraftStore.ts:138).
// Lane F: the attachment types (verbatim, composerDraftStore.ts:153-162) for lifted composer context records.
// The lifted TraitsPicker is always given onModelOptionsChange in GOAT 2, so it never writes options into a draft.
import type { ChatFileAttachment, ChatImageAttachment } from "~/types";
import type { EnvironmentId, ThreadId } from "@goat/contracts";
import * as Schema from "effect/Schema";

export const DraftId = Schema.String.pipe(Schema.brand("DraftId"));
export type DraftId = typeof DraftId.Type;

interface Goat2DraftStoreState {
  readonly draftThreadsByThreadKey: Readonly<Record<string, { environmentId: EnvironmentId; threadId: ThreadId }>>;
  readonly setProviderModelOptions: (...args: ReadonlyArray<unknown>) => void;
  readonly getDraftSession: (
    draftId: DraftId,
  ) => { readonly environmentId: EnvironmentId; readonly threadId: ThreadId } | null;
  /** Lane F, gap G6 (questionAttachmentDrafts): GOAT 2 keeps no v1 drafts, so a question has no attachments. */
  readonly getComposerDraft: (draftId: DraftId) => { readonly images: ReadonlyArray<unknown>; readonly files: ReadonlyArray<unknown> } | null;
}

const state: Goat2DraftStoreState = {
  draftThreadsByThreadKey: {},
  setProviderModelOptions: () => {
    throw new Error("GOAT 2 has no v1 composer drafts; pass onModelOptionsChange to TraitsPicker.");
  },
  getDraftSession: () => null,
  getComposerDraft: () => null,
};

export function useComposerDraftStore<T>(selector: (store: Goat2DraftStoreState) => T): T {
  return selector(state);
}
/** v1's zustand store read outside React (questionAttachmentDrafts.ts countQuestionAttachments). */
useComposerDraftStore.getState = (): Goat2DraftStoreState => state;

export interface ComposerImageAttachment extends Omit<ChatImageAttachment, "previewUrl"> {
  previewUrl: string;
  file: File;
}

export interface ComposerFileAttachment extends Omit<ChatFileAttachment, "previewUrl"> {
  file: File | null;
  uploadedAttachmentId?: string;
  uploadEnvironmentId?: EnvironmentId;
}

/** Lane F wp8 (thread sidebar): GOAT 2 keeps no v1 composer drafts per thread, so no row shows v1's unsent-draft pen. */
export function useThreadHasUnsentDraft(_threadRef: unknown): boolean {
  return false;
}
