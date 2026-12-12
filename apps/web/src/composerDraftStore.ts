// Seam for v1 apps/web/src/composerDraftStore.ts (goat 916b5ccc1b2), shared by lanes F and P2-M. v1's 4,000-line draft
// store is not carried: GOAT 2 keeps drafts in its own composer. DraftId keeps v1's schema (composerDraftStore.ts:138).
// Lane F: the attachment types (verbatim, composerDraftStore.ts:153-162) for lifted composer context records.
// The lifted TraitsPicker is always given onModelOptionsChange in GOAT 2, so it never writes options into a draft.
// P3-T wp5b: PersistedComposerImageAttachment (composerDraftStore.ts:143-151), ComposerThreadDraftState (:331-349) and
// composerDraftHasUserContent (:351-369), verbatim, for the lifted composerSideChatPresentation.ts.
// Lane F (owner new-thread brief part 1): the lifted DraftHeroHeadline reads the new thread's draft session (its target
// project, seam goat2/newThreadDraft.ts) and an empty v1 draft for it: GOAT 2's composer holds the typed text, so v1
// always retargets through useNewThreadHandler (DraftHeroHeadline.tsx:189-201). setLogicalProjectDraftThreadId,
// applyStickyState and setModelSelection answer that path too (target, nothing sticky, the project's model).
// P3-D: diff line comments are kept per thread (or draft) as the draft's review comments (v1 composerDraftStore.ts:577-590,
// 3602-3650: kept per thread, replaced by id); a zustand store so the composer sees them change.
import type { ChatFileAttachment, ChatImageAttachment } from "~/types";
import {
  SnapShotSource,
  type EnvironmentId,
  type ModelSelection,
  type PreviewAnnotationPayload,
  type PreviewTabContextRecord,
  type ProviderInstanceId,
  type ProviderInteractionMode,
  type ResponseContextRecord,
  type RuntimeMode,
  type ThreadContextRecord,
  type ThreadId,
  type ProjectId,
} from "@goat2/contracts";
import type { TerminalContextDraft } from "./lib/terminalContext";
import type { ReviewCommentContext } from "./reviewCommentContext";
import * as Schema from "effect/Schema";
import type { ScopedProjectRef, ScopedThreadRef } from "@goat2/contracts";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { create } from "zustand";
import { useSyncExternalStore } from "react";
import { GOAT2_NEW_THREAD_DRAFT_ID, newThreadDraftSession, setNewThreadWorkspace, subscribeNewThreadDraft, targetNewThread } from "./newThreadDraft";
import type { DraftSshDestination } from "./lib/draftSshDestination";
export { useWebT as useDraftWebT } from "./i18n/index.ts";
// Lane F (new-thread brief, BranchToolbar): v1 re-exports these from lib/draftSshDestination (composerDraftStore.ts:109).
export { draftSshDestinationsEqual, type DraftSshDestination } from "./lib/draftSshDestination";

export const DraftId = Schema.String.pipe(Schema.brand("DraftId"));
export type DraftId = typeof DraftId.Type;
/** v1 composerDraftStore.ts:135-136, verbatim (the lifted chatThreadActions.ts names it). */
const DraftThreadEnvModeSchema = Schema.Literals(["local", "worktree"]);
export type DraftThreadEnvMode = typeof DraftThreadEnvModeSchema.Type;

interface Goat2DraftSession {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly projectId: ProjectId;
  readonly logicalProjectKey?: string;
  readonly promotedTo?: null;
  // Lane F (BranchToolbar): the new thread's workspace (v1 DraftSessionState branch / worktreePath / envMode / ssh).
  readonly branch?: string | null;
  readonly worktreePath?: string | null;
  readonly envMode?: DraftThreadEnvMode;
  readonly sshDestination?: DraftSshDestination | null;
  readonly startFromOrigin?: boolean;
  readonly environmentSelection?: "auto" | "manual";
}

interface Goat2DraftStoreState {
  readonly setFileUpload: (target: ComposerThreadTarget, id: string, environmentId: EnvironmentId, attachmentId: string) => void;
  readonly markFileUploadMissing: (target: ComposerThreadTarget, id: string, environmentId: EnvironmentId, attachmentId: string) => boolean;
  readonly draftThreadsByThreadKey: Readonly<Record<string, { environmentId: EnvironmentId; threadId: ThreadId }>>;
  readonly setProviderModelOptions: (...args: ReadonlyArray<unknown>) => void;
  readonly getDraftSession: (draftId: DraftId) => Goat2DraftSession | null;
  /** Lane F, gap G6 (questionAttachmentDrafts): GOAT 2 keeps no v1 drafts, so a question has no attachments.
   * P3-D: a thread's diff line comments are its draft's only content (reviewComments). */
  readonly getComposerDraft: (target: ComposerThreadTarget) => ComposerThreadDraftState | null;
  readonly setLogicalProjectDraftThreadId: (logicalProjectKey: string, projectRef: ScopedProjectRef, draftId: DraftId) => void;
  readonly applyStickyState: (draftId: DraftId) => void;
  readonly setModelSelection: (draftId: DraftId, modelSelection: ModelSelection | null, options?: { readonly replaceOptions?: boolean }) => void;
  /** P3-D: review comments a diff line comment adds for the thread's composer (v1's inline prompt reference waits for
   * the composer side). */
  readonly reviewCommentsByThreadKey: Readonly<Record<string, ReadonlyArray<ReviewCommentContext>>>;
  /** S2-15: browser element picker & page annotations waiting for the thread's composer. */
  readonly previewAnnotationsByThreadKey: Readonly<Record<string, ReadonlyArray<PreviewAnnotationPayload>>>;
  /** The draft getComposerDraft returns per key: kept until its comments/annotations change, so a selector reading it sees the
   * same object between changes (v1 returned its stored draft; a fresh object each read loops useSyncExternalStore). */
  readonly draftsByThreadKey: Readonly<Record<string, ComposerThreadDraftState>>;
  readonly addReviewComment: (target: ComposerThreadTarget, comment: ReviewCommentContext) => void;
  readonly removeReviewComment: (target: ComposerThreadTarget, commentId: string) => void;
  readonly addPreviewAnnotation: (target: ComposerThreadTarget, annotation: PreviewAnnotationPayload) => void;
  readonly removePreviewAnnotation: (target: ComposerThreadTarget, annotationId: string) => void;
  /** Lane F (BranchToolbar): GOAT 2 keeps no drafts for started threads (v1 getDraftThreadByRef, :420). */
  readonly getDraftThreadByRef: (threadRef: unknown) => Goat2DraftSession | null;
  /** Lane F (BranchToolbar): v1 setDraftThreadContext (:463-480) for the new thread's workspace. */
  readonly setDraftThreadContext: (
    target: unknown,
    options: { readonly branch?: string | null; readonly worktreePath?: string | null; readonly envMode?: DraftThreadEnvMode; readonly startFromOrigin?: boolean; readonly [key: string]: unknown },
  ) => void;
}

/** v1 ComposerThreadTarget (composerDraftStore.ts): a thread or a draft. */
export type ComposerThreadTarget = ScopedThreadRef | DraftId;
const draftKey = (target: ComposerThreadTarget) => (typeof target === "string" ? target : scopedThreadKey(target));

const emptyDraft = (): ComposerThreadDraftState => ({
  prompt: "", images: [], files: [], nonPersistedImageIds: [], persistedAttachments: [], terminalContexts: [], previewAnnotations: [],
  reviewComments: [], threadContexts: [], replyTo: null, previewTabs: [], modelSelectionByProvider: {}, activeProvider: null,
  runtimeMode: null, interactionMode: null,
});

const EMPTY_NEW_THREAD_DRAFT: ComposerThreadDraftState = emptyDraft();

/** A key's review comments, preview annotations, and its draft change together; an empty key drops its draft entry. */
function withDraftContextItems(
  state: Goat2DraftStoreState,
  key: string,
  comments: ReviewCommentContext[],
  annotations: PreviewAnnotationPayload[],
): Pick<
  Goat2DraftStoreState,
  "reviewCommentsByThreadKey" | "previewAnnotationsByThreadKey" | "draftsByThreadKey"
> {
  const { [key]: _comments, ...otherComments } = state.reviewCommentsByThreadKey;
  const { [key]: _annotations, ...otherAnnotations } = state.previewAnnotationsByThreadKey;
  const { [key]: _draft, ...otherDrafts } = state.draftsByThreadKey;
  const nextComments = comments.length === 0 ? otherComments : { ...otherComments, [key]: comments };
  const nextAnnotations =
    annotations.length === 0 ? otherAnnotations : { ...otherAnnotations, [key]: annotations };
  if (comments.length === 0 && annotations.length === 0) {
    return {
      reviewCommentsByThreadKey: nextComments,
      previewAnnotationsByThreadKey: nextAnnotations,
      draftsByThreadKey: otherDrafts,
    };
  }
  const existing = state.draftsByThreadKey[key];
  return {
    reviewCommentsByThreadKey: nextComments,
    previewAnnotationsByThreadKey: nextAnnotations,
    draftsByThreadKey: {
      ...otherDrafts,
      [key]: {
        ...(existing ?? emptyDraft()),
        reviewComments: comments,
        previewAnnotations: annotations,
      },
    },
  };
}

const store = create<Goat2DraftStoreState>()((set, get) => ({
  draftThreadsByThreadKey: {},
  setFileUpload: (target, id, environmentId, attachmentId) => set((state) => {
    const key = draftKey(target), draft = state.draftsByThreadKey[key];
    if (!draft) return state;
    return { draftsByThreadKey: { ...state.draftsByThreadKey, [key]: { ...draft, files: draft.files.map((file) => file.id === id ? { ...file, uploadEnvironmentId: environmentId, uploadedAttachmentId: attachmentId } : file) } } };
  }),
  markFileUploadMissing: (target, id, environmentId, attachmentId) => {
    const key = draftKey(target);
    let marked = false;
    set((state) => {
      const draft = state.draftsByThreadKey[key];
      if (!draft?.files.some((file) => file.id === id && file.file === null && file.uploadEnvironmentId === environmentId && file.uploadedAttachmentId === attachmentId)) return state;
      marked = true;
      return { draftsByThreadKey: { ...state.draftsByThreadKey, [key]: { ...draft, files: draft.files.map((file) => {
        if (file.id !== id) return file;
        const copy = { ...file }; delete copy.uploadEnvironmentId; delete copy.uploadedAttachmentId; return copy;
      }) } } };
    });
    return marked;
  },
  setProviderModelOptions: () => {
    throw new Error("GOAT 2 has no v1 composer drafts; pass onModelOptionsChange to TraitsPicker.");
  },
  getDraftSession: (draftId) => (draftId === GOAT2_NEW_THREAD_DRAFT_ID ? newThreadDraftSession() : null),
  getComposerDraft: (target) =>
    get().draftsByThreadKey[draftKey(target)] ?? (target === GOAT2_NEW_THREAD_DRAFT_ID ? EMPTY_NEW_THREAD_DRAFT : null),
  setLogicalProjectDraftThreadId: (logicalProjectKey, projectRef, draftId) => {
    if (draftId === GOAT2_NEW_THREAD_DRAFT_ID) targetNewThread(projectRef, logicalProjectKey, true);
  },
  applyStickyState: () => {},
  setModelSelection: () => {},
  getDraftThreadByRef: () => null,
  setDraftThreadContext: (target, options) => {
    if (target !== GOAT2_NEW_THREAD_DRAFT_ID) return;
    setNewThreadWorkspace({
      ...(options.envMode !== undefined ? { envMode: options.envMode } : {}),
      ...(options.branch !== undefined ? { branch: options.branch } : {}),
      ...(options.worktreePath !== undefined ? { worktreePath: options.worktreePath } : {}),
      ...(options.startFromOrigin !== undefined ? { startFromOrigin: options.startFromOrigin } : {}),
    });
  },
  reviewCommentsByThreadKey: {},
  previewAnnotationsByThreadKey: {},
  draftsByThreadKey: {},
  addReviewComment: (target, comment) =>
    set((state) => {
      const key = draftKey(target);
      const currentComments = state.reviewCommentsByThreadKey[key] ?? [];
      const currentAnnotations = [...(state.previewAnnotationsByThreadKey[key] ?? [])];
      return withDraftContextItems(
        state,
        key,
        [...currentComments.filter((entry) => entry.id !== comment.id), { ...comment }],
        currentAnnotations,
      );
    }),
  removeReviewComment: (target, commentId) =>
    set((state) => {
      const key = draftKey(target);
      const currentComments = state.reviewCommentsByThreadKey[key];
      if (!currentComments?.some((entry) => entry.id === commentId)) return state;
      const currentAnnotations = [...(state.previewAnnotationsByThreadKey[key] ?? [])];
      return withDraftContextItems(
        state,
        key,
        currentComments.filter((entry) => entry.id !== commentId),
        currentAnnotations,
      );
    }),
  addPreviewAnnotation: (target, annotation) =>
    set((state) => {
      const key = draftKey(target);
      const currentComments = [...(state.reviewCommentsByThreadKey[key] ?? [])];
      const currentAnnotations = state.previewAnnotationsByThreadKey[key] ?? [];
      return withDraftContextItems(
        state,
        key,
        currentComments,
        [...currentAnnotations.filter((entry) => entry.id !== annotation.id), { ...annotation }],
      );
    }),
  removePreviewAnnotation: (target, annotationId) =>
    set((state) => {
      const key = draftKey(target);
      const currentAnnotations = state.previewAnnotationsByThreadKey[key];
      if (!currentAnnotations?.some((entry) => entry.id === annotationId)) return state;
      const currentComments = [...(state.reviewCommentsByThreadKey[key] ?? [])];
      return withDraftContextItems(
        state,
        key,
        currentComments,
        currentAnnotations.filter((entry) => entry.id !== annotationId),
      );
    }),
}));

export function useComposerDraftStore<T>(selector: (store: Goat2DraftStoreState) => T): T {
  // v1 consumers read the session through this store; GOAT 2 keeps it in a separate external store.
  return useSyncExternalStore(
    (notify) => {
      const stopDraft = subscribeNewThreadDraft(notify);
      const stopStore = store.subscribe(notify);
      return () => { stopDraft(); stopStore(); };
    },
    () => selector(store.getState()),
    () => selector(store.getState()),
  );
}
/** v1's zustand store read outside React (questionAttachmentDrafts.ts countQuestionAttachments). */
useComposerDraftStore.getState = (): Goat2DraftStoreState => store.getState();

export interface ComposerImageAttachment extends Omit<ChatImageAttachment, "previewUrl"> {
  previewUrl: string;
  file: File;
  uploadedAttachmentId?: string;
  uploadEnvironmentId?: EnvironmentId;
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

export const PersistedComposerImageAttachment = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  mimeType: Schema.String,
  sizeBytes: Schema.Number,
  source: Schema.optional(SnapShotSource),
  dataUrl: Schema.String,
});
export type PersistedComposerImageAttachment = typeof PersistedComposerImageAttachment.Type;

export interface ComposerThreadDraftState {
  prompt: string;
  images: ComposerImageAttachment[];
  files: ComposerFileAttachment[];
  nonPersistedImageIds: string[];
  persistedAttachments: PersistedComposerImageAttachment[];
  terminalContexts: TerminalContextDraft[];
  previewAnnotations: PreviewAnnotationPayload[];
  reviewComments: ReviewCommentContext[];
  threadContexts: ThreadContextRecord[];
  /** The response this message replies to. It becomes a context record when the message is sent. */
  replyTo: ResponseContextRecord | null;
  previewTabs: PreviewTabContextRecord[];
  modelSelectionByProvider: Partial<Record<ProviderInstanceId, ModelSelection>>;
  activeProvider: ProviderInstanceId | null;
  modelSelectionExplicit?: boolean;
  runtimeMode: RuntimeMode | null;
  interactionMode: ProviderInteractionMode | null;
}

export function composerDraftHasUserContent(
  draft: ComposerThreadDraftState | null | undefined,
): boolean {
  if (!draft) {
    return false;
  }
  return (
    draft.prompt.trim().length > 0 ||
    draft.images.length > 0 ||
    draft.files.length > 0 ||
    draft.persistedAttachments.length > 0 ||
    draft.terminalContexts.length > 0 ||
    draft.previewAnnotations.length > 0 ||
    draft.reviewComments.length > 0 ||
    draft.threadContexts.length > 0 ||
    draft.previewTabs.length > 0 ||
    draft.replyTo !== null
  );
}

/** P3-F (lifted FileMarkdownSelectionToolbar): v1 composerDraftStore.ts:1094-1099, verbatim. */
export function composerTargetKey(target: ScopedThreadRef | DraftId): string {
  if (typeof target === "string") {
    return target.trim();
  }
  return scopedThreadKey(target);
}
