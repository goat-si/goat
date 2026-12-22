// Media Studio controller (web): the draft, the resolved configured model, the option rules from @goat2/client
// (expected size, tiers, quality, format, model-switch carry-over), provider ON/OFF toggles, inline Vault API key
// updates, and the actions every studio surface calls.
import { useSyncExternalStore } from "react";
import {
  buildMediaStudioRequest,
  filterConfiguredMediaModels,
  isMediaPixelSize,
  MEDIA_STUDIO_RATIOS,
  mediaModelQualities,
  mediaStudioDraftFromItem,
  mediaStudioEffectiveOptions,
  mediaStudioExpectedOutput,
  mediaStudioFormats,
  mediaStudioOperation,
  mediaStudioRatios,
  mediaStudioSupportsTransparent,
  mediaStudioTiers,
  resolveMediaStudioModel,
  withMediaStudioMode,
  withMediaStudioModel,
  withMediaStudioShape,
  withMediaStudioTransparent,
  type MediaLibraryItem,
  type MediaModelCapability,
  type MediaProviderStatus,
  type MediaStudioDraft,
  type MediaStudioEffectiveOptions,
  type MediaStudioExpectedOutput,
  type MediaStudioItemIntent,
  type MediaStudioMode,
  type MediaStudioOptionChange,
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
import { getMediaStudioOptionsMemory, mediaStudioStore, setMediaStudioDraft, useMediaStudioDraft } from "../../media-gen/studio.ts";

/** The options the last model switch could not keep, shown as one quiet line until the next switch or option pick. */
export interface MediaStudioSwitchNotice {
  readonly modelName: string;
  readonly changes: ReadonlyArray<MediaStudioOptionChange>;
}

let switchNotice: MediaStudioSwitchNotice | null = null;
const noticeListeners = new Set<() => void>();
function setSwitchNotice(next: MediaStudioSwitchNotice | null): void {
  if (next === switchNotice) return;
  switchNotice = next;
  for (const listener of noticeListeners) listener();
}
function subscribeNotice(listener: () => void): () => void {
  noticeListeners.add(listener);
  return () => {
    noticeListeners.delete(listener);
  };
}
const getNotice = () => switchNotice;

export interface MediaStudioController {
  readonly draft: MediaStudioDraft;
  readonly caps: MediaCapabilitiesState;
  /** Strictly configured (`detected && enabled`) models for the current mode. */
  readonly models: ReadonlyArray<MediaModelCapability>;
  readonly providers: ReadonlyArray<MediaProviderStatus>;
  readonly model: MediaModelCapability | null;
  /** Shapes the model offers, studio order first. */
  readonly ratios: ReadonlyArray<string>;
  /** Output tiers people pick (1K, 2K, 720p), smallest first; empty when the model sets the size. */
  readonly tiers: ReadonlyArray<string>;
  /** No tiers, but the model names its sizes in pixels: the shape picks the size (GPT Image on any host). */
  readonly shapeSetsSize: boolean;
  readonly qualities: ReadonlyArray<string>;
  /** Formats the model writes (no JPEG while a transparent background is on). */
  readonly formats: ReadonlyArray<string>;
  readonly supportsTransparent: boolean;
  /** What the draft runs with on this model (what the request sends and the controls show as chosen). */
  readonly options: MediaStudioEffectiveOptions;
  /** Shape, tier and width x height (or "the model decides") for the size result line. */
  readonly expected: MediaStudioExpectedOutput;
  /** Options the last model switch changed, or null. */
  readonly notice: MediaStudioSwitchNotice | null;
  /** Capabilities answered and no configured & enabled model is available for the current mode. */
  readonly needsKey: boolean;
  /** Configured models exist for this mode, but the draft's selected provider/model is now inactive and requires an explicit choice. */
  readonly needsModelSelection: boolean;
  setMode(mode: MediaStudioMode): void;
  selectModel(model: MediaModelCapability): void;
  setShape(ratio: string): void;
  setTier(tier: string): void;
  setQuality(quality: string): void;
  setFormat(format: string): void;
  setTransparent(on: boolean): void;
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
  const notice = useSyncExternalStore(subscribeNotice, getNotice, getNotice);
  const models = filterConfiguredMediaModels(caps.data, mediaStudioOperation(draft.mode));
  const providers = caps.data?.providers ?? [];
  const model = resolveMediaStudioModel(caps.data, draft);
  const ratios = mediaStudioRatios(model, MEDIA_STUDIO_RATIOS);
  const options = mediaStudioEffectiveOptions(draft, model);
  const needsKey = caps.status === "ready" && models.length === 0;
  const needsModelSelection = caps.status === "ready" && models.length > 0 && (model === null || !model.configured);
  /** An option pick answers the last switch notice. */
  const edit = (next: (d: MediaStudioDraft) => MediaStudioDraft) => {
    setSwitchNotice(null);
    setMediaStudioDraft(next);
  };

  return {
    draft,
    caps,
    models,
    providers,
    model,
    ratios,
    tiers: mediaStudioTiers(model),
    shapeSetsSize: mediaStudioTiers(model).length === 0 && (model?.resolutions ?? []).some((r) => isMediaPixelSize(r)),
    qualities: mediaModelQualities(model),
    formats: mediaStudioFormats(model, options.transparentBackground),
    supportsTransparent: draft.mode !== "video" && mediaStudioSupportsTransparent(model),
    options,
    expected: mediaStudioExpectedOutput(draft, model),
    notice,
    needsKey,
    needsModelSelection,
    setMode: (mode) => edit((d) => withMediaStudioMode(d, mode, getMediaStudioOptionsMemory())),
    selectModel: (chosen) => {
      const result = withMediaStudioModel(draft, model, chosen);
      setMediaStudioDraft(result.draft);
      setSwitchNotice(result.changes.length > 0 ? { modelName: chosen.displayName, changes: result.changes } : null);
    },
    setShape: (ratio) => edit((d) => withMediaStudioShape(d, ratio)),
    setTier: (tier) => edit((d) => ({ ...d, resolution: tier })),
    setQuality: (quality) => edit((d) => ({ ...d, quality })),
    setFormat: (format) => edit((d) => ({ ...d, outputFormat: format })),
    setTransparent: (on) => edit((d) => withMediaStudioTransparent(d, model, on)),
    patch: (patch) => setMediaStudioDraft((d) => ({ ...d, ...patch })),
    fromItem: (item, intent) => {
      // The item's own model (configured or not) tells Reuse which recorded options were real choices.
      const itemModel = caps.data?.models.find((m) => m.provider === item.provider && m.modelId === item.model) ?? null;
      edit((d) => mediaStudioDraftFromItem(d, item, intent, itemModel));
    },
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
