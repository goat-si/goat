// Media Studio prompt draft shared by Web and Mobile: what the prompt bar holds (mode, prompt, model, ratio, count,
// references), how a library item fills it (Edit, Reuse, Use as reference) and how it becomes a validated request for
// the thread-less studio routes.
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

export type MediaStudioMode = "image" | "edit" | "video";

export const MEDIA_STUDIO_MODES: ReadonlyArray<MediaStudioMode> = ["image", "video", "edit"];

export interface MediaStudioReference {
  /** Host path accepted as a reference / mask / first-frame input (a library item's inputPath or an upload's path). */
  readonly path: string;
  /** Host-relative or local preview URL for the thumbnail chip. */
  readonly previewUrl?: string | null | undefined;
  /** Library item the reference came from. */
  readonly itemId?: string | null | undefined;
}

export interface MediaStudioDraft {
  readonly mode: MediaStudioMode;
  readonly prompt: string;
  /** Chosen provider route paired with `modelId`; null uses the default configured model. */
  readonly provider: string | null;
  /** Chosen model id; null uses the default for the mode (first configured). */
  readonly modelId: string | null;
  readonly aspectRatio: string | null;
  readonly resolution: string | null;
  /** Parallel image requests (1-4); videos always run one. */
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

/**
 * The configured model the draft runs on using composite `(provider, modelId)` identity.
 * Never silently falls back from an explicit unconfigured/stale selection to a different provider;
 * when no model is explicitly selected (`modelId === null`), returns the first configured model.
 */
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

/** Ratios the model accepts, in the studio's order first; an empty list means the model picks. */
export function mediaStudioRatios(model: MediaModelCapability | null, preferred: ReadonlyArray<string>): string[] {
  if (!model) return [...preferred];
  const accepted = new Set(model.aspectRatios);
  const ordered = preferred.filter((r) => accepted.has(r));
  for (const r of model.aspectRatios) if (!ordered.includes(r)) ordered.push(r);
  return ordered;
}

/** Switching mode keeps the prompt and references, drops options the new mode's model does not take. */
export function withMediaStudioMode(draft: MediaStudioDraft, mode: MediaStudioMode): MediaStudioDraft {
  if (draft.mode === mode) return draft;
  return { ...draft, mode, provider: null, modelId: null, resolution: null, durationSeconds: null, maskPath: mode === "edit" ? draft.maskPath : null };
}

export type MediaStudioItemIntent = "edit" | "reuse" | "reference";

/** How a library item fills the draft: Edit starts an edit from it, Reuse copies its settings, Reference adds it. */
export function mediaStudioDraftFromItem(
  draft: MediaStudioDraft,
  item: MediaLibraryItem,
  intent: MediaStudioItemIntent,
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
  return {
    ...draft,
    mode,
    prompt: item.prompt,
    provider: item.provider || null,
    modelId: item.model,
    aspectRatio: item.aspectRatio ?? draft.aspectRatio,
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
    provider === "opencodex"
  ) {
    return provider;
  }
  return undefined;
}

export type MediaStudioBuildResult =
  | { readonly ok: true; readonly request: MediaStudioGenerateRequest; readonly count: number }
  | { readonly ok: false; readonly issue: MediaValidationIssue | { readonly code: "no_model" | "needs_source"; readonly field: string; readonly message: string } };

/** The validated request for the draft, or the first issue (UIs translate issue.code). */
export function buildMediaStudioRequest(draft: MediaStudioDraft, model: MediaModelCapability | null): MediaStudioBuildResult {
  if (!model) return { ok: false, issue: { code: "no_model", field: "model", message: "No model is available." } };
  const prompt = draft.prompt.trim();
  const provider = providerChoice(model.provider);
  const ratio = draft.aspectRatio && model.aspectRatios.includes(draft.aspectRatio) ? draft.aspectRatio : undefined;
  const resolution = draft.resolution && model.resolutions.includes(draft.resolution) ? draft.resolution : undefined;
  const refs = draft.references.map((r) => r.path);
  if (draft.mode === "video") {
    const duration =
      draft.durationSeconds !== null && model.durationsSeconds.includes(draft.durationSeconds)
        ? draft.durationSeconds
        : model.durationsSeconds[0];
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
  };
  const issue = validateMediaImageRequest(args, model)[0];
  if (issue) return { ok: false, issue };
  const count = Math.max(1, Math.min(MEDIA_STUDIO_MAX_COUNT, Math.floor(draft.count)));
  return draft.mode === "edit"
    ? { ok: true, request: { operation: "edit_image", args }, count }
    : { ok: true, request: { operation: "generate_image", args }, count };
}
