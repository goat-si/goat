// Media Studio controller (web): the draft, the resolved configured model, provider ON/OFF toggles,
// inline Vault API key updates, and the actions every studio surface calls.
import {
  buildMediaStudioRequest,
  filterConfiguredMediaModels,
  MEDIA_STUDIO_RATIOS,
  mediaStudioDraftFromItem,
  mediaStudioOperation,
  mediaStudioRatios,
  resolveMediaStudioModel,
  withMediaStudioMode,
  type MediaLibraryItem,
  type MediaModelCapability,
  type MediaProviderStatus,
  type MediaStudioDraft,
  type MediaStudioItemIntent,
  type MediaStudioMode,
} from "@goat2/client";
import {
  deleteMediaProviderKeyViaApi,
  saveMediaProviderKeyViaApi,
  setMediaProviderEnabledViaApi,
  uploadMediaInputViaApi,
} from "../../media-gen/api.ts";
import {
  applyMediaCapabilities,
  useMediaCapabilities,
  type MediaCapabilitiesState,
} from "../../media-gen/capabilitiesStore.ts";
import { mediaStudioStore, setMediaStudioDraft, useMediaStudioDraft } from "../../media-gen/studio.ts";

export interface MediaStudioController {
  readonly draft: MediaStudioDraft;
  readonly caps: MediaCapabilitiesState;
  /** Strictly configured (`detected && enabled`) models for the current mode. */
  readonly models: ReadonlyArray<MediaModelCapability>;
  readonly providers: ReadonlyArray<MediaProviderStatus>;
  readonly model: MediaModelCapability | null;
  readonly ratios: ReadonlyArray<string>;
  /** Capabilities answered and no configured & enabled model is available for the current mode. */
  readonly needsKey: boolean;
  /** Configured models exist for this mode, but the draft's selected provider/model is now inactive and requires an explicit choice. */
  readonly needsModelSelection: boolean;
  setMode(mode: MediaStudioMode): void;
  selectModel(model: MediaModelCapability): void;
  patch(patch: Partial<MediaStudioDraft>): void;
  fromItem(item: MediaLibraryItem, intent: MediaStudioItemIntent): void;
  removeReference(path: string): void;
  /** Keeps a local image on the host and adds it as a reference; false when the upload failed. */
  addReferenceFile(file: File): Promise<boolean>;
  /** Toggle a media provider ON or OFF (persisted on host; updates MCP + Web + Mobile). */
  toggleProvider(provider: string, enabled: boolean): Promise<void>;
  /** Save or rotate a BYOK API key into the host secrets vault (never localStorage). */
  saveProviderKey(provider: string, apiKey: string): Promise<void>;
  /** Remove a stored BYOK API key from the host secrets vault. */
  deleteProviderKey(provider: string): Promise<void>;
  /** Starts the request(s); returns the refusal code (empty_prompt, needs_source, no_model, ...) or null. */
  generate(): string | null;
}

export function useMediaStudioController(): MediaStudioController {
  const draft = useMediaStudioDraft();
  const caps = useMediaCapabilities();
  const models = filterConfiguredMediaModels(caps.data, mediaStudioOperation(draft.mode));
  const providers = caps.data?.providers ?? [];
  const model = resolveMediaStudioModel(caps.data, draft);
  const ratios = mediaStudioRatios(model, MEDIA_STUDIO_RATIOS);
  const needsKey = caps.status === "ready" && models.length === 0;
  const needsModelSelection = caps.status === "ready" && models.length > 0 && (model === null || !model.configured);

  return {
    draft,
    caps,
    models,
    providers,
    model,
    ratios,
    needsKey,
    needsModelSelection,
    setMode: (mode) => setMediaStudioDraft((d) => withMediaStudioMode(d, mode)),
    selectModel: (chosen) =>
      setMediaStudioDraft((d) => ({
        ...d,
        provider: chosen.provider,
        modelId: chosen.modelId,
        resolution: null,
        durationSeconds: null,
      })),
    patch: (patch) => setMediaStudioDraft((d) => ({ ...d, ...patch })),
    fromItem: (item, intent) => setMediaStudioDraft((d) => mediaStudioDraftFromItem(d, item, intent)),
    removeReference: (path) =>
      setMediaStudioDraft((d) => ({
        ...d,
        references: d.references.filter((r) => r.path !== path),
        maskPath: d.references[0]?.path === path ? null : d.maskPath,
      })),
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
    async toggleProvider(provider, enabled) {
      const updated = await setMediaProviderEnabledViaApi(provider, enabled);
      applyMediaCapabilities(updated);
      if (!enabled && model?.provider === provider) {
        // Keep the disabled route pinned in the draft so resolution returns null and demands an
        // explicit model choice instead of silently switching to another (potentially paid) route.
        setMediaStudioDraft((d) =>
          d.modelId === null
            ? { ...d, provider: model.provider, modelId: model.modelId }
            : d,
        );
      }
    },
    async saveProviderKey(provider, apiKey) {
      const updated = await saveMediaProviderKeyViaApi(provider, apiKey);
      applyMediaCapabilities(updated);
    },
    async deleteProviderKey(provider) {
      const updated = await deleteMediaProviderKeyViaApi(provider);
      applyMediaCapabilities(updated);
      if (model?.provider === provider) {
        setMediaStudioDraft((d) =>
          d.modelId === null
            ? { ...d, provider: model.provider, modelId: model.modelId }
            : d,
        );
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
