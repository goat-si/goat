// Media Studio controller (web): the draft, the resolved model and the actions every studio surface calls.
import {
  buildMediaStudioRequest,
  filterMediaModels,
  MEDIA_STUDIO_RATIOS,
  mediaStudioDraftFromItem,
  mediaStudioOperation,
  mediaStudioRatios,
  resolveMediaStudioModel,
  withMediaStudioMode,
  type MediaLibraryItem,
  type MediaModelCapability,
  type MediaStudioDraft,
  type MediaStudioItemIntent,
  type MediaStudioMode,
} from "@goat2/client";
import { uploadMediaInputViaApi } from "./api.ts";
import { useMediaCapabilities, type MediaCapabilitiesState } from "./capabilitiesStore.ts";
import { mediaStudioStore, setMediaStudioDraft, useMediaStudioDraft } from "./studio.ts";

export interface MediaStudioController {
  readonly draft: MediaStudioDraft;
  readonly caps: MediaCapabilitiesState;
  readonly models: ReadonlyArray<MediaModelCapability>;
  readonly model: MediaModelCapability | null;
  readonly ratios: ReadonlyArray<string>;
  /** Capabilities answered and the chosen model has no key on the host. */
  readonly needsKey: boolean;
  setMode(mode: MediaStudioMode): void;
  patch(patch: Partial<MediaStudioDraft>): void;
  fromItem(item: MediaLibraryItem, intent: MediaStudioItemIntent): void;
  removeReference(path: string): void;
  /** Keeps a local image on the host and adds it as a reference; false when the upload failed. */
  addReferenceFile(file: File): Promise<boolean>;
  /** Starts the request(s); returns the refusal code (empty_prompt, needs_source, no_model, ...) or null. */
  generate(): string | null;
}

export function useMediaStudioController(): MediaStudioController {
  const draft = useMediaStudioDraft();
  const caps = useMediaCapabilities();
  const models = filterMediaModels(caps.data, mediaStudioOperation(draft.mode));
  const model = resolveMediaStudioModel(caps.data, draft);
  const ratios = mediaStudioRatios(model, MEDIA_STUDIO_RATIOS);
  const needsKey = caps.status === "ready" && (model === null || !model.configured);
  return {
    draft,
    caps,
    models,
    model,
    ratios,
    needsKey,
    setMode: (mode) => setMediaStudioDraft((d) => withMediaStudioMode(d, mode)),
    patch: (patch) => setMediaStudioDraft((d) => ({ ...d, ...patch })),
    fromItem: (item, intent) => setMediaStudioDraft((d) => mediaStudioDraftFromItem(d, item, intent)),
    removeReference: (path) =>
      setMediaStudioDraft((d) => {
        const removed = d.references.find((r) => r.path === path);
        if (removed?.previewUrl?.startsWith("blob:")) URL.revokeObjectURL(removed.previewUrl);
        return { ...d, references: d.references.filter((r) => r.path !== path), maskPath: d.references[0]?.path === path ? null : d.maskPath };
      }),
    async addReferenceFile(file) {
      try {
        const uploaded = await uploadMediaInputViaApi(file);
        const previewUrl = URL.createObjectURL(file);
        setMediaStudioDraft((d) => ({ ...d, references: [...d.references, { path: uploaded.path, previewUrl }] }));
        return true;
      } catch {
        return false;
      }
    },
    generate() {
      const built = buildMediaStudioRequest(draft, model);
      if (!built.ok) return built.issue.code;
      mediaStudioStore().generate(built.request, built.count);
      return null;
    },
  };
}
