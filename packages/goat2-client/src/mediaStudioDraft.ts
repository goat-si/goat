import type {
  MediaCapabilitiesResponse,
  MediaLibraryItem,
  MediaModelCapability,
  MediaOperation,
  MediaProviderChoice,
} from "@goat2/contracts-rs";
import {
  defaultMediaModel,
  filterConfiguredMediaModels,
  validateMediaImageRequest,
  validateMediaVideoRequest,
  type MediaValidationIssue,
} from "./mediaGen.ts";
import type { MediaStudioGenerateRequest } from "./mediaStudioStore.ts";
import { isMediaPixelSize, mediaModelOutputFormats, mediaStudioEffectiveOptions, mediaStudioShapes, withRememberedMediaStudioOptions, type MediaStudioOptionsMemory } from "./mediaStudioDraftOptions.ts";

export {
  defaultMediaStudioFormat,
  defaultMediaStudioQuality,
  defaultMediaStudioTier,
  isLargeMediaTier,
  isMediaPixelSize,
  MEDIA_STUDIO_OPTIONS_STORAGE_KEY,
  mediaModelOutputFormats,
  mediaModelOutputSizes,
  mediaModelQualities,
  mediaStudioEffectiveOptions,
  mediaStudioExpectedOutput,
  mediaStudioFormats,
  mediaStudioRememberedOptions,
  mediaStudioShapes,
  mediaStudioSupportsTransparent,
  mediaStudioTiers,
  mediaTierMagnitude,
  parseMediaStudioOptionsMemory,
  rememberMediaStudioOptions,
  serializeMediaStudioOptionsMemory,
  withMediaStudioModel,
  withMediaStudioShape,
  withMediaStudioTransparent,
  withRememberedMediaStudioOptions,
  type MediaStudioEffectiveOptions,
  type MediaStudioExpectedOutput,
  type MediaStudioModelSwitch,
  type MediaStudioOptionChange,
  type MediaStudioOptionField,
  type MediaStudioOptionsMemory,
  type MediaStudioRememberedOptions,
} from "./mediaStudioDraftOptions.ts";

export type MediaStudioMode = "image" | "edit" | "video";

export const MEDIA_STUDIO_MODES: ReadonlyArray<MediaStudioMode> = ["image", "video", "edit"];

export interface MediaStudioReference {
  readonly path: string;
  readonly previewUrl?: string | null | undefined;
  readonly itemId?: string | null | undefined;
}

export interface MediaStudioDraft {
  readonly mode: MediaStudioMode;
  readonly prompt: string;
  readonly provider: string | null;
  readonly modelId: string | null;
  readonly aspectRatio: string | null;
  readonly resolution: string | null;
  readonly quality: string | null;
  readonly outputFormat: string | null;
  readonly transparentBackground: boolean;
  readonly count: number;
  readonly durationSeconds: number | null;
  readonly references: ReadonlyArray<MediaStudioReference>;
  readonly maskPath: string | null;
  readonly audio: boolean;
}

export const EMPTY_MEDIA_STUDIO_DRAFT: MediaStudioDraft = {
  mode: "image",
  prompt: "",
  provider: null,
  modelId: null,
  aspectRatio: "1:1",
  resolution: null,
  quality: null,
  outputFormat: null,
  transparentBackground: false,
  count: 1,
  durationSeconds: null,
  references: [],
  maskPath: null,
  audio: true,
};

export const MEDIA_STUDIO_MAX_COUNT = 4;

export function mediaStudioOperation(mode: MediaStudioMode): MediaOperation {
  return mode === "video" ? "generate_video" : mode === "edit" ? "edit_image" : "generate_image";
}

// Resolves composite (provider, modelId); never falls back across providers for an explicit stale selection.
export function resolveMediaStudioModel(
  capabilities: MediaCapabilitiesResponse | null | undefined,
  draft: Pick<MediaStudioDraft, "mode" | "modelId"> & { readonly provider?: string | null | undefined },
): MediaModelCapability | null {
  const operation = mediaStudioOperation(draft.mode);
  const configured = filterConfiguredMediaModels(capabilities, operation);
  if (draft.modelId === null) {
    return defaultMediaModel(capabilities, operation);
  }
  if (draft.provider) {
    return (
      configured.find((m) => m.provider === draft.provider && m.modelId === draft.modelId) ?? null
    );
  }
  const matches = configured.filter((m) => m.modelId === draft.modelId);
  return matches.length === 1 ? (matches[0] ?? null) : null;
}

export function mediaStudioRatios(model: MediaModelCapability | null, preferred: ReadonlyArray<string>): string[] {
  if (!model) return [...preferred];
  const shapes = mediaStudioShapes(model);
  const accepted = new Set(shapes);
  const ordered = preferred.filter((r) => accepted.has(r));
  for (const r of shapes) if (!ordered.includes(r)) ordered.push(r);
  return ordered;
}

export function withMediaStudioMode(draft: MediaStudioDraft, mode: MediaStudioMode, memory?: MediaStudioOptionsMemory): MediaStudioDraft {
  if (draft.mode === mode) return draft;
  const base: MediaStudioDraft = { ...draft, mode, provider: null, modelId: null, resolution: null, durationSeconds: null, maskPath: mode === "edit" ? draft.maskPath : null };
  return memory ? withRememberedMediaStudioOptions(base, memory, mode) : base;
}

export type MediaStudioItemIntent = "edit" | "reuse" | "reference";

// `itemModel` prevents Reuse from restoring a host-recorded file format that the model does not expose as a choice.
export function mediaStudioDraftFromItem(
  draft: MediaStudioDraft,
  item: MediaLibraryItem,
  intent: MediaStudioItemIntent,
  itemModel?: MediaModelCapability | null,
): MediaStudioDraft {
  const reference: MediaStudioReference = { path: item.inputPath, previewUrl: item.thumbUrl ?? item.url ?? null, itemId: item.id };
  if (intent === "edit") {
    return { ...draft, mode: "edit", provider: null, modelId: null, references: [reference], maskPath: null, prompt: "" };
  }
  if (intent === "reference") {
    if (item.kind !== "image" || draft.references.some((r) => r.path === reference.path)) return draft;
    return { ...draft, references: [...draft.references, reference] };
  }
  const mode: MediaStudioMode = item.kind === "video" ? "video" : item.operation === "edit_image" ? "edit" : "image";
  const resolution = item.resolution ? (isMediaPixelSize(item.resolution) || item.resolution.trim().toLowerCase() === "auto" ? null : item.resolution) : draft.resolution;
  const seconds = item.kind === "video" && typeof item.durationMs === "number" && item.durationMs > 0 ? Math.round(item.durationMs / 1000) : null;
  return {
    ...draft,
    mode,
    prompt: item.prompt,
    provider: item.provider || null,
    modelId: item.model,
    aspectRatio: item.aspectRatio ?? draft.aspectRatio,
    resolution,
    quality: item.quality ?? draft.quality,
    outputFormat:
      item.outputFormat && (!itemModel || mediaModelOutputFormats(itemModel).some((f) => f.toLowerCase() === item.outputFormat?.toLowerCase()))
        ? item.outputFormat
        : draft.outputFormat,
    transparentBackground: item.transparentBackground ?? draft.transparentBackground,
    durationSeconds: seconds ?? draft.durationSeconds,
    audio: item.kind === "video" && typeof item.hasAudio === "boolean" ? item.hasAudio : draft.audio,
    references: mode === "edit" ? draft.references : [],
  };
}

function providerChoice(provider: string | undefined): MediaProviderChoice | undefined {
  if (
    provider === "openai" ||
    provider === "google" ||
    provider === "xai" ||
    provider === "codex_cli" ||
    provider === "antigravity_cli" ||
    provider === "grok_cli"
  ) {
    return provider;
  }
  return undefined;
}

export type MediaStudioBuildResult =
  | { readonly ok: true; readonly request: MediaStudioGenerateRequest; readonly count: number }
  | { readonly ok: false; readonly issue: MediaValidationIssue | { readonly code: "no_model" | "needs_source"; readonly field: string; readonly message: string } };

export function buildMediaStudioRequest(draft: MediaStudioDraft, model: MediaModelCapability | null): MediaStudioBuildResult {
  if (!model) return { ok: false, issue: { code: "no_model", field: "model", message: "No model is available." } };
  const prompt = draft.prompt.trim();
  const provider = providerChoice(model.provider);
  const options = mediaStudioEffectiveOptions(draft, model);
  const ratio = options.aspectRatio ?? undefined;
  const resolution = options.resolution ?? undefined;
  const refs = draft.references.map((r) => r.path);
  if (draft.mode === "video") {
    const duration = options.durationSeconds ?? undefined;
    const [first, ...rest] = refs;
    const useFirstFrame = model.supportsFirstFrame && first !== undefined;
    const references = useFirstFrame ? rest : refs;
    const args = {
      prompt,
      model: model.modelId,
      ...(provider ? { provider } : {}),
      ...(useFirstFrame ? { imagePath: first } : {}),
      ...(references.length > 0 ? { referenceImages: references } : {}),
      ...(duration !== undefined ? { durationSeconds: duration } : {}),
      ...(ratio ? { aspectRatio: ratio } : {}),
      ...(resolution ? { resolution } : {}),
      ...(model.supportsAudio ? { audio: draft.audio } : {}),
    };
    const issue = validateMediaVideoRequest(args, model)[0];
    if (issue) return { ok: false, issue };
    return { ok: true, request: { operation: "generate_video", args }, count: 1 };
  }
  if (draft.mode === "edit" && refs.length === 0) {
    return { ok: false, issue: { code: "needs_source", field: "referenceImages", message: "Pick an image to edit." } };
  }
  const args = {
    prompt,
    model: model.modelId,
    ...(provider ? { provider } : {}),
    ...(refs.length > 0 ? { referenceImages: refs } : {}),
    ...(ratio ? { aspectRatio: ratio } : {}),
    ...(resolution ? { resolution } : {}),
    ...(draft.mode === "edit" && draft.maskPath && model.supportsMask ? { maskPath: draft.maskPath } : {}),
    ...(options.quality ? { quality: options.quality } : {}),
    ...(options.transparentBackground ? { transparentBackground: true } : {}),
    ...(options.outputFormat ? { outputFormat: options.outputFormat } : {}),
  };
  const issue = validateMediaImageRequest(args, model)[0];
  if (issue) return { ok: false, issue };
  const count = Math.max(1, Math.min(MEDIA_STUDIO_MAX_COUNT, Math.floor(draft.count)));
  return draft.mode === "edit"
    ? { ok: true, request: { operation: "edit_image", args }, count }
    : { ok: true, request: { operation: "generate_image", args }, count };
}
