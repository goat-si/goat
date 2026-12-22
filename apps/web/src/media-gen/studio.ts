// Media Studio (web): the one studio store and prompt draft every studio surface shares (the full page, the chat's
// right-panel inspector, the lightbox), plus "open the studio with this" from anywhere in the tree.
import { useSyncExternalStore } from "react";
import {
  createMediaStudioStore,
  EMPTY_MEDIA_STUDIO_DRAFT,
  MEDIA_STUDIO_OPTIONS_STORAGE_KEY,
  mediaStudioDraftFromItem,
  parseMediaStudioOptionsMemory,
  rememberMediaStudioOptions,
  resolveMediaStudioModel,
  serializeMediaStudioOptionsMemory,
  withRememberedMediaStudioOptions,
  type MediaLibraryItem,
  type MediaStudioDraft,
  type MediaStudioItemIntent,
  type MediaStudioOptionsMemory,
  type MediaStudioState,
  type MediaStudioStore,
} from "@goat2/client";
import {
  deleteMediaLibraryItemViaApi,
  editImageViaApi,
  fetchMediaLibraryViaApi,
  generateImageViaApi,
  generateVideoViaApi,
  updateMediaLibraryItemViaApi,
} from "./api.ts";
import {
  ensureMediaCapabilitiesLoaded,
  onBeforeMediaCapabilitiesUpdate,
} from "./capabilitiesStore.ts";

let studio: MediaStudioStore | null = null;

/** The page's library + pending generations; created on first use and kept for the session. */
export function mediaStudioStore(): MediaStudioStore {
  if (studio) return studio;
  studio = createMediaStudioStore(
    {
      list: (query, signal) => fetchMediaLibraryViaApi(query, signal),
      update: (id, args) => updateMediaLibraryItemViaApi(id, args),
      remove: (id) => deleteMediaLibraryItemViaApi(id),
      generate: (request, signal) =>
        request.operation === "generate_video"
          ? generateVideoViaApi(null, request.args, signal)
          : request.operation === "edit_image"
            ? editImageViaApi(null, request.args, signal)
            : generateImageViaApi(null, request.args, signal),
    },
    { createAbort: () => new AbortController() },
  );
  return studio;
}

export function useMediaStudioState(): MediaStudioState {
  const store = mediaStudioStore();
  return useSyncExternalStore(store.subscribe, store.getState, store.getState);
}

// The last options of each mode survive a restart (localStorage); prompts, references and masks never do.
function readOptionsMemory(): MediaStudioOptionsMemory {
  try {
    return parseMediaStudioOptionsMemory(globalThis.localStorage?.getItem(MEDIA_STUDIO_OPTIONS_STORAGE_KEY));
  } catch {
    return {};
  }
}

let optionsMemory: MediaStudioOptionsMemory = readOptionsMemory();

/** The remembered options per mode (a mode switch brings its own back). */
export function getMediaStudioOptionsMemory(): MediaStudioOptionsMemory {
  return optionsMemory;
}

function rememberOptions(value: MediaStudioDraft): void {
  const next = rememberMediaStudioOptions(optionsMemory, value);
  if (next === optionsMemory) return;
  optionsMemory = next;
  try {
    globalThis.localStorage?.setItem(MEDIA_STUDIO_OPTIONS_STORAGE_KEY, serializeMediaStudioOptionsMemory(next));
  } catch {
    // Storage full or blocked: the options still hold for this session.
  }
}

const draftListeners = new Set<() => void>();
let draft: MediaStudioDraft = withRememberedMediaStudioOptions(EMPTY_MEDIA_STUDIO_DRAFT, optionsMemory);
/** Bumped when something outside the prompt bar fills it, so the bar can focus its prompt. */
let draftFocusNonce = 0;

function emitDraft(): void {
  for (const listener of draftListeners) listener();
}

function subscribeDraft(listener: () => void): () => void {
  draftListeners.add(listener);
  return () => {
    draftListeners.delete(listener);
  };
}

export function getMediaStudioDraft(): MediaStudioDraft {
  return draft;
}

export function setMediaStudioDraft(next: MediaStudioDraft | ((current: MediaStudioDraft) => MediaStudioDraft)): void {
  const value = typeof next === "function" ? next(draft) : next;
  if (value === draft) return;
  // Local previews (blob: URLs of picked files) the new draft no longer shows are released.
  const kept = new Set(value.references.map((r) => r.previewUrl));
  for (const r of draft.references) {
    if (r.previewUrl?.startsWith("blob:") && !kept.has(r.previewUrl)) URL.revokeObjectURL(r.previewUrl);
  }
  draft = value;
  rememberOptions(value);
  emitDraft();
}

// Before ANY capabilities refresh or mutation replaces a ready snapshot, pin an implicit default
// `(provider, modelId)` into the draft so saving a BYOK key or refreshing capabilities can never
// silently switch Generate from a free CLI/local route to a newly appearing paid BYOK provider.
onBeforeMediaCapabilitiesUpdate((prev) => {
  if (draft.modelId !== null) return;
  const active = resolveMediaStudioModel(prev, draft);
  if (!active) return;
  setMediaStudioDraft((current) =>
    current.modelId === null ? { ...current, provider: active.provider, modelId: active.modelId } : current,
  );
});

export function useMediaStudioDraft(): MediaStudioDraft {
  return useSyncExternalStore(subscribeDraft, getMediaStudioDraft, getMediaStudioDraft);
}

const getFocusNonce = () => draftFocusNonce;
export function useMediaStudioFocusNonce(): number {
  return useSyncExternalStore(subscribeDraft, getFocusNonce, getFocusNonce);
}

export interface OpenMediaStudioRequest {
  readonly item?: MediaLibraryItem | undefined;
  readonly intent?: MediaStudioItemIntent | undefined;
  readonly prompt?: string | undefined;
  /** Open this item in the lightbox once the page shows. */
  readonly viewItemId?: string | undefined;
}

const openListeners = new Set<(request: OpenMediaStudioRequest) => void>();
let pendingView: string | null = null;

/** Fills the prompt bar (Edit / Reuse / Use as reference / a prompt) and switches to the Media Studio page. */
export function openMediaStudio(request: OpenMediaStudioRequest = {}): void {
  ensureMediaCapabilitiesLoaded();
  if (request.item && request.intent) {
    const item = request.item;
    const intent = request.intent;
    setMediaStudioDraft((current) => mediaStudioDraftFromItem(current, item, intent));
    draftFocusNonce += 1;
    emitDraft();
  } else if (request.prompt !== undefined) {
    const prompt = request.prompt;
    setMediaStudioDraft((current) => ({ ...current, prompt }));
    draftFocusNonce += 1;
    emitDraft();
  }
  if (request.viewItemId) pendingView = request.viewItemId;
  for (const listener of openListeners) listener(request);
}

export function onOpenMediaStudio(listener: (request: OpenMediaStudioRequest) => void): () => void {
  openListeners.add(listener);
  return () => {
    openListeners.delete(listener);
  };
}

/** The item a caller asked the page to show in the lightbox (read once). */
export function takePendingMediaView(): string | null {
  const id = pendingView;
  pendingView = null;
  return id;
}

export {
  formatFriendlyMediaModelLabel,
  formatMediaModelDisplayName,
  formatMediaProviderName,
  formatMediaRatioLabel,
  formatMediaSizeLabel,
  mediaErrorKindMessage,
  mediaFormatLabel,
  mediaQualityLabel,
  mediaRatioDescriptorKey,
  sanitizeMediaErrorMessage,
} from "./displayFormat.ts";
