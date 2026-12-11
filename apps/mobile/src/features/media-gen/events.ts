import type { EnvironmentId } from "@goat2/contracts";
import { EMPTY_MEDIA_STUDIO_DRAFT, mediaStudioDraftFromItem, type MediaLibraryItem, type MediaStudioDraft, type MediaStudioItemIntent } from "@goat2/client";

const drafts = new Map<EnvironmentId, MediaStudioDraft>();
const listeners = new Map<EnvironmentId, Set<() => void>>();
let navigate: ((id: EnvironmentId) => void) | null = null;
export function registerMobileMediaStudioNavigation(handler: (id: EnvironmentId) => void): void { navigate = handler; }
export function getMobileMediaStudioDraft(id: EnvironmentId): MediaStudioDraft { return drafts.get(id) ?? EMPTY_MEDIA_STUDIO_DRAFT; }
export function subscribeMobileMediaStudioDraft(id: EnvironmentId, listener: () => void): () => void {
  let set = listeners.get(id);
  if (!set) { set = new Set(); listeners.set(id, set); }
  set.add(listener);
  return () => { set.delete(listener); };
}
export function updateMobileMediaStudioDraft(id: EnvironmentId, update: (draft: MediaStudioDraft) => MediaStudioDraft): void {
  drafts.set(id, update(getMobileMediaStudioDraft(id)));
  for (const listener of listeners.get(id) ?? []) listener();
}
export function openMobileMediaStudio(input: { readonly environmentId: EnvironmentId; readonly item?: MediaLibraryItem; readonly intent?: MediaStudioItemIntent; readonly prompt?: string; readonly model?: string; readonly aspectRatio?: string; readonly mode?: MediaStudioDraft["mode"] }): void {
  updateMobileMediaStudioDraft(input.environmentId, (draft) => {
    const next = input.item ? mediaStudioDraftFromItem(draft, input.item, input.intent ?? "reuse") : draft;
    return { ...next, ...(input.prompt !== undefined ? { prompt: input.prompt } : {}), ...(input.model !== undefined ? { modelId: input.model } : {}), ...(input.aspectRatio !== undefined ? { aspectRatio: input.aspectRatio } : {}), ...(input.mode !== undefined ? { mode: input.mode } : {}) };
  });
  navigate?.(input.environmentId);
}
