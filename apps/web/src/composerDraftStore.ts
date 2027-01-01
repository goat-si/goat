// Compatibility with v1 composerDraftStore.ts @916b5ccc1b2. The composer owns typed text,
// so DraftHeroHeadline can retarget the empty new-thread draft via useNewThreadHandler.
// Keep review comments and preview annotations here so lifted selectors observe changes.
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
import { DraftId, type DraftThreadEnvMode } from "./lib/draftIdentity";
import type { DraftSshDestination } from "./lib/draftSshDestination";
export { useWebT as useDraftWebT } from "./i18n/index.ts";
export { DraftId, type DraftThreadEnvMode } from "./lib/draftIdentity";
export { type DraftSshDestination } from "./lib/draftSshDestination";

interface Goat2DraftSession {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly projectId: ProjectId;
  readonly logicalProjectKey?: string;
  readonly promotedTo?: null;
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
  readonly getComposerDraft: (target: ComposerThreadTarget) => ComposerThreadDraftState | null;
  readonly setLogicalProjectDraftThreadId: (logicalProjectKey: string, projectRef: ScopedProjectRef, draftId: DraftId) => void;
  readonly applyStickyState: (draftId: DraftId) => void;
  readonly setModelSelection: (draftId: DraftId, modelSelection: ModelSelection | null, options?: { readonly replaceOptions?: boolean }) => void;
  readonly reviewCommentsByThreadKey: Readonly<Record<string, ReadonlyArray<ReviewCommentContext>>>;
  readonly previewAnnotationsByThreadKey: Readonly<Record<string, ReadonlyArray<PreviewAnnotationPayload>>>;
  /** The draft getComposerDraft returns per key: kept until its comments/annotations change, so a selector reading it sees the
   * same object between changes (v1 returned its stored draft; a fresh object each read loops useSyncExternalStore). */
  readonly draftsByThreadKey: Readonly<Record<string, ComposerThreadDraftState>>;
  readonly addReviewComment: (target: ComposerThreadTarget, comment: ReviewCommentContext) => void;
  readonly removeReviewComment: (target: ComposerThreadTarget, commentId: string) => void;
  readonly addPreviewAnnotation: (target: ComposerThreadTarget, annotation: PreviewAnnotationPayload) => void;
  readonly removePreviewAnnotation: (target: ComposerThreadTarget, annotationId: string) => void;
  /** Started threads have no draft session. */
  readonly getDraftThreadByRef: (threadRef: unknown) => Goat2DraftSession | null;
  readonly setDraftThreadContext: (
    target: unknown,
    options: { readonly branch?: string | null; readonly worktreePath?: string | null; readonly envMode?: DraftThreadEnvMode; readonly startFromOrigin?: boolean; readonly [key: string]: unknown },
  ) => void;
}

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
    }, options.environmentSelection === "auto" ? "auto" : "manual");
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

/** The sidebar has no v1 unsent draft to mark for a started thread. */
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
