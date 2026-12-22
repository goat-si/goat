import type {
  CompactMediaGenRef,
  MediaCapabilitiesResponse,
  MediaCliAuthState,
  MediaEditImageArgs,
  MediaGenerateImageArgs,
  MediaGenerateVideoArgs,
  MediaGenerationResult,
  MediaInputUploadResult,
  MediaKind,
  MediaLibraryItem,
  MediaLibraryOrigin,
  MediaLibraryPage,
  MediaLibraryUpdateArgs,
  MediaModelCapability,
  MediaOperation,
  MediaProviderChoice,
  MediaProviderPreferenceArgs,
  MediaProviderStatus,
  MediaRouteKind,
  MediaSaveOutputArgs,
  MediaSaveOutputResult,
  MediaVideoKeyframe,
} from "@goat2/contracts-rs";

export type {
  CompactMediaGenRef,
  MediaCliAuthState,
  MediaInputUploadResult,
  MediaLibraryItem,
  MediaLibraryOrigin,
  MediaLibraryPage,
  MediaLibraryUpdateArgs,
  MediaCapabilitiesResponse,
  MediaEditImageArgs,
  MediaGenerateImageArgs,
  MediaGenerateVideoArgs,
  MediaGenerationResult,
  MediaKind,
  MediaModelCapability,
  MediaOperation,
  MediaProviderChoice,
  MediaProviderPreferenceArgs,
  MediaProviderStatus,
  MediaRouteKind,
  MediaSaveOutputArgs,
  MediaSaveOutputResult,
  MediaVideoKeyframe,
};

export type MediaGenCardStatus = "running" | "completed" | "failed" | "interrupted";

/** What a subscription CLI provider row shows: not installed, not signed in, or signed in. */
export type MediaCliAuthView = "not_installed" | "not_signed_in" | "signed_in";

/**
 * The install and sign-in state of a subscription CLI (`byos_cli`) provider: the host's `cliAuth`,
 * or `detected` alone from a host older than that field (or a state this client does not know).
 */
export function mediaProviderCliAuth(provider: Pick<MediaProviderStatus, "cliAuth" | "detected">): MediaCliAuthView {
  switch (provider.cliAuth) {
    case "not_installed":
      return "not_installed";
    case "not_signed_in":
      return "not_signed_in";
    case "signed_in":
      return "signed_in";
    default:
      return provider.detected ? "signed_in" : "not_signed_in";
  }
}

export interface MediaGenCardData {
  readonly jobId?: string | undefined;
  readonly kind: MediaKind;
  readonly operation: MediaOperation;
  readonly status: MediaGenCardStatus;
  readonly provider?: string | undefined;
  readonly model?: string | undefined;
  readonly attachmentId?: string | undefined;
  readonly blobPath?: string | undefined;
  readonly savedPath?: string | undefined;
  readonly mimeType?: string | undefined;
  readonly width?: number | undefined;
  readonly height?: number | undefined;
  readonly durationMs?: number | undefined;
  readonly sha256?: string | undefined;
  readonly prompt?: string | undefined;
  readonly revisedPrompt?: string | undefined;
  readonly aspectRatio?: string | undefined;
  readonly resolution?: string | undefined;
  readonly referenceCount: number;
  readonly keyframeCount: number;
  readonly hasAudio?: boolean | undefined;
  readonly transparentBackground?: boolean | undefined;
  readonly errorMessage?: string | undefined;
}

export interface MediaGenDynamicToolLike {
  readonly toolName?: string | null | undefined;
  readonly status?: string | null | undefined;
  readonly toolSummary?: string | null | undefined;
  readonly input?: unknown;
  readonly output?: unknown;
  readonly outputMeta?: unknown;
}

export interface MediaValidationIssue {
  readonly code:
    | "empty_prompt"
    | "sunset_model"
    | "transparent_jpeg_conflict"
    | "r2v_resolution_cap"
    | "keyframe_grid_collision"
    | "keyframe_out_of_range"
    | "invalid_output_path"
    | "too_many_references"
    | "unsupported_operation";
  readonly field: string;
  readonly message: string;
}

const IMAGE_TOOL_NAMES = new Set([
  "media.generate_image",
  "media.edit_image",
  "generate_image",
  "edit_image",
  "generate_image_tool_call",
  "image_gen",
  "image_gen.imagegen",
  "image_edit",
  "generateimage",
  "image_generator",
  "image-generator",
]);

const VIDEO_TOOL_NAMES = new Set([
  "media.generate_video",
  "generate_video",
  "generate_video_tool_call",
  "image_to_video",
  "reference_to_video",
  "generatevideo",
  "generatevideotoolcall",
  "video_gen",
  "video_edit",
  "video_extend",
]);

const SUNSET_MODEL_PREFIXES = ["sora", "v1/videos"];

function normalizeToolName(name: string | null | undefined): string {
  if (!name) return "";
  const trimmed = name.trim().toLowerCase();
  if (trimmed.startsWith("mcp__goat__")) {
    return trimmed.slice("mcp__goat__".length).replaceAll("_", ".");
  }
  return trimmed;
}

export function isMediaGenToolName(name: string | null | undefined): boolean {
  const normalized = normalizeToolName(name);
  if (!normalized) return false;
  if (IMAGE_TOOL_NAMES.has(normalized) || VIDEO_TOOL_NAMES.has(normalized)) return true;
  if (normalized === "media_generate_image" || normalized === "media_edit_image" || normalized === "media_generate_video") {
    return true;
  }
  return normalized.endsWith(".generate_image") || normalized.endsWith(".edit_image") || normalized.endsWith(".generate_video");
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function strField(obj: Record<string, unknown> | undefined, keys: readonly string[]): string | undefined {
  if (!obj) return undefined;
  for (const key of keys) {
    const raw = obj[key];
    if (typeof raw === "string") {
      const trimmed = raw.trim();
      if (trimmed.length > 0) return trimmed;
    }
  }
  return undefined;
}

function numField(obj: Record<string, unknown> | undefined, keys: readonly string[]): number | undefined {
  if (!obj) return undefined;
  for (const key of keys) {
    const raw = obj[key];
    if (typeof raw === "number" && Number.isFinite(raw) && raw >= 0) return raw;
  }
  return undefined;
}

function boolField(obj: Record<string, unknown> | undefined, keys: readonly string[]): boolean | undefined {
  if (!obj) return undefined;
  for (const key of keys) {
    const raw = obj[key];
    if (typeof raw === "boolean") return raw;
  }
  return undefined;
}

function arrayLen(obj: Record<string, unknown> | undefined, keys: readonly string[]): number {
  if (!obj) return 0;
  for (const key of keys) {
    const raw = obj[key];
    if (Array.isArray(raw)) return raw.length;
  }
  return 0;
}

function inferKindAndOperation(toolName: string, meta?: CompactMediaGenRef | null): {
  kind: MediaKind;
  operation: MediaOperation;
} {
  if (meta?.kind) {
    const op: MediaOperation =
      meta.operation ?? (meta.kind === "video" ? "generate_video" : "generate_image");
    return { kind: meta.kind, operation: op };
  }
  const normalized = normalizeToolName(toolName);
  if (
    VIDEO_TOOL_NAMES.has(normalized) ||
    normalized === "media_generate_video" ||
    normalized.includes("video")
  ) {
    return { kind: "video", operation: "generate_video" };
  }
  if (normalized.includes("edit")) {
    return { kind: "image", operation: "edit_image" };
  }
  return { kind: "image", operation: "generate_image" };
}

function normalizeStatus(raw: string | null | undefined, metaStatus?: string): MediaGenCardStatus {
  const s = (metaStatus ?? raw ?? "").trim().toLowerCase();
  if (s === "failed" || s === "error") return "failed";
  if (s === "interrupted" || s === "cancelled" || s === "canceled") return "interrupted";
  if (s === "running" || s === "in_progress" || s === "pending" || s === "queued") return "running";
  return "completed";
}

function inferProviderFromToolName(toolName: string): string | undefined {
  const lower = toolName.trim().toLowerCase();
  if (lower === "generateimage" || lower === "generatevideo" || lower === "generatevideotoolcall") {
    return "cursor";
  }
  if (lower === "generate_image_tool_call" || lower === "generate_video_tool_call") {
    return "xai";
  }
  if (lower === "image-generator" || lower === "image_generator") {
    return "antigravity";
  }
  return undefined;
}

/**
 * Extract structured `MediaGenCardData` from any dynamic tool item representing
 * a first-class `media.*` call or Path A native capture (Grok, Cursor, Antigravity, Codex).
 */
export function extractMediaGenCardData(item: MediaGenDynamicToolLike): MediaGenCardData | null {
  const outputMetaObj = asRecord(item.outputMeta);
  const meta = asRecord(outputMetaObj?.mediaGen) as CompactMediaGenRef | undefined;
  const outputObj = asRecord(item.output);
  const embeddedMeta = asRecord(outputObj?.mediaGen) as CompactMediaGenRef | undefined;
  const resolvedMeta = meta ?? embeddedMeta;
  const toolName = item.toolName ?? "";

  if (!resolvedMeta && !isMediaGenToolName(toolName)) {
    return null;
  }

  const inputObj = asRecord(item.input);
  const { kind, operation } = inferKindAndOperation(toolName, resolvedMeta);
  const status = normalizeStatus(item.status, resolvedMeta?.status);

  const prompt =
    resolvedMeta?.prompt ??
    strField(outputObj, ["prompt"]) ??
    strField(inputObj, ["prompt", "description"]);
  const revisedPrompt =
    resolvedMeta?.revisedPrompt ?? strField(outputObj, ["revisedPrompt", "revised_prompt"]);
  const savedPath =
    resolvedMeta?.savedPath ??
    strField(outputObj, ["savedPath", "saved_path", "filePath", "file_path", "outputPath", "output_path"]) ??
    strField(inputObj, ["outputPath", "output_path", "filePath", "file_path"]) ??
    (item.toolSummary && !item.toolSummary.includes("\n") && item.toolSummary.includes(".")
      ? item.toolSummary.trim()
      : undefined);

  const durationSeconds = numField(inputObj, ["durationSeconds", "duration_seconds", "duration"]);
  const durationMs =
    resolvedMeta?.durationMs ??
    numField(outputObj, ["durationMs", "duration_ms"]) ??
    (durationSeconds !== undefined ? Math.round(durationSeconds * 1000) : undefined);

  const referenceCount =
    resolvedMeta?.referenceCount ??
    numField(outputObj, ["referenceCount", "reference_count"]) ??
    arrayLen(inputObj, ["referenceImages", "reference_images", "referenceImagePaths", "reference_image_paths"]);
  const keyframeCount =
    resolvedMeta?.keyframeCount ??
    numField(outputObj, ["keyframeCount", "keyframe_count"]) ??
    arrayLen(inputObj, ["keyframes"]);

  const errorMessage =
    status === "failed"
      ? strField(outputObj, ["error", "message", "reason"]) ??
        (typeof item.output === "string" && item.output.trim().length > 0 ? item.output.trim().slice(0, 240) : undefined)
      : undefined;

  return {
    jobId: resolvedMeta?.jobId ?? strField(outputObj, ["jobId", "job_id"]),
    kind,
    operation,
    status,
    provider:
      resolvedMeta?.provider ??
      strField(outputObj, ["provider"]) ??
      strField(inputObj, ["provider"]) ??
      inferProviderFromToolName(toolName),
    model:
      resolvedMeta?.model ??
      strField(outputObj, ["model"]) ??
      strField(inputObj, ["model"]),
    attachmentId:
      resolvedMeta?.attachmentId ?? strField(outputObj, ["attachmentId", "attachment_id"]),
    blobPath: strField(outputObj, ["blobPath", "blob_path"]),
    savedPath,
    mimeType:
      resolvedMeta?.mimeType ??
      strField(outputObj, ["mimeType", "mime_type"]) ??
      (kind === "video" ? "video/mp4" : "image/png"),
    width: resolvedMeta?.width ?? numField(outputObj, ["width"]),
    height: resolvedMeta?.height ?? numField(outputObj, ["height"]),
    durationMs,
    sha256: resolvedMeta?.sha256 ?? strField(outputObj, ["sha256"]),
    prompt,
    revisedPrompt,
    aspectRatio:
      resolvedMeta?.aspectRatio ??
      strField(outputObj, ["aspectRatio", "aspect_ratio"]) ??
      strField(inputObj, ["aspectRatio", "aspect_ratio"]),
    resolution: strField(outputObj, ["resolution"]) ?? strField(inputObj, ["resolution"]),
    referenceCount,
    keyframeCount,
    hasAudio: boolField(outputObj, ["hasAudio", "has_audio"]) ?? boolField(inputObj, ["audio"]),
    transparentBackground:
      boolField(outputObj, ["transparentBackground", "transparent_background"]) ??
      boolField(inputObj, ["transparentBackground", "transparent_background"]),
    errorMessage,
  };
}

export const MEDIA_ROUTE_ORDER: ReadonlyArray<MediaRouteKind> = ["byos_cli", "byok"];

export interface MediaModelRouteGroup {
  readonly routeKind: MediaRouteKind;
  readonly models: ReadonlyArray<MediaModelCapability>;
}

/** Stable composite identity `(provider, modelId)` preventing cross-route collisions. */
export function mediaModelKey(model: Pick<MediaModelCapability, "provider" | "modelId">): string {
  return `${model.provider}:${model.modelId}`;
}

export function mediaModelRouteKind(model: Pick<MediaModelCapability, "provider" | "routeKind">): MediaRouteKind {
  if (model.routeKind === "byos_cli" || model.routeKind === "byok") {
    return model.routeKind;
  }
  if (
    model.provider === "codex_cli" ||
    model.provider === "antigravity_cli" ||
    model.provider === "grok_cli"
  ) {
    return "byos_cli";
  }
  return "byok";
}

export function filterMediaModels(
  capabilities: MediaCapabilitiesResponse | null | undefined,
  operation: MediaOperation,
): ReadonlyArray<MediaModelCapability> {
  if (!capabilities) return [];
  return capabilities.models.filter((model) => model.operations.includes(operation));
}

/** Only logged-in / key-configured AND user-enabled models for `operation`. */
export function filterConfiguredMediaModels(
  capabilities: MediaCapabilitiesResponse | null | undefined,
  operation: MediaOperation,
): ReadonlyArray<MediaModelCapability> {
  return filterMediaModels(capabilities, operation).filter((model) => model.configured);
}

/** Group models by execution route (`byos_cli` -> `byok`), omitting empty groups. */
export function groupMediaModelsByRoute(
  models: ReadonlyArray<MediaModelCapability>,
): ReadonlyArray<MediaModelRouteGroup> {
  const buckets = new Map<MediaRouteKind, MediaModelCapability[]>();
  for (const model of models) {
    const kind = mediaModelRouteKind(model);
    const list = buckets.get(kind) ?? [];
    list.push(model);
    buckets.set(kind, list);
  }
  const groups: MediaModelRouteGroup[] = [];
  for (const routeKind of MEDIA_ROUTE_ORDER) {
    const list = buckets.get(routeKind);
    if (list && list.length > 0) {
      groups.push({ routeKind, models: list });
    }
  }
  return groups;
}

export function defaultMediaModel(
  capabilities: MediaCapabilitiesResponse | null | undefined,
  operation: MediaOperation,
): MediaModelCapability | null {
  const configured = filterConfiguredMediaModels(capabilities, operation);
  return configured[0] ?? null;
}

export function isSunsetMediaModel(model: string | null | undefined): boolean {
  if (!model) return false;
  const lower = model.trim().toLowerCase();
  return SUNSET_MODEL_PREFIXES.some((prefix) => lower.startsWith(prefix));
}

export function validateMediaOutputPath(outputPath: string | null | undefined): MediaValidationIssue | null {
  if (!outputPath || outputPath.trim().length === 0) return null;
  const trimmed = outputPath.trim();
  for (let i = 0; i < trimmed.length; i += 1) {
    const code = trimmed.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) {
      return {
        code: "invalid_output_path",
        field: "outputPath",
        message: "Output path cannot contain control characters.",
      };
    }
  }
  const segments = trimmed.split(/[\\/]/);
  if (segments.includes("..")) {
    return {
      code: "invalid_output_path",
      field: "outputPath",
      message: "Output path cannot traverse parent directories ('..').",
    };
  }
  return null;
}

export function validateMediaImageRequest(
  args: MediaGenerateImageArgs | MediaEditImageArgs,
  capability?: MediaModelCapability | null,
): ReadonlyArray<MediaValidationIssue> {
  const issues: MediaValidationIssue[] = [];
  if (args.prompt.trim().length === 0) {
    issues.push({
      code: "empty_prompt",
      field: "prompt",
      message: "Enter a prompt to generate an image.",
    });
  }
  if (isSunsetMediaModel(args.model)) {
    issues.push({
      code: "sunset_model",
      field: "model",
      message: "That model has been retired by its provider.",
    });
  }
  const format = args.outputFormat?.trim().toLowerCase();
  if (args.transparentBackground && (format === "jpeg" || format === "jpg")) {
    issues.push({
      code: "transparent_jpeg_conflict",
      field: "outputFormat",
      message: "Transparent backgrounds require PNG or WebP output.",
    });
  }
  const refs = args.referenceImages?.length ?? 0;
  if (capability && refs > capability.maxReferenceImages) {
    issues.push({
      code: "too_many_references",
      field: "referenceImages",
      message: `This model accepts at most ${capability.maxReferenceImages} reference images.`,
    });
  }
  const pathIssue = validateMediaOutputPath(args.outputPath);
  if (pathIssue) issues.push(pathIssue);
  return issues;
}

export function validateMediaVideoRequest(
  args: MediaGenerateVideoArgs,
  capability?: MediaModelCapability | null,
): ReadonlyArray<MediaValidationIssue> {
  const issues: MediaValidationIssue[] = [];
  if (args.prompt.trim().length === 0) {
    issues.push({
      code: "empty_prompt",
      field: "prompt",
      message: "Enter a prompt to generate a video.",
    });
  }
  if (isSunsetMediaModel(args.model)) {
    issues.push({
      code: "sunset_model",
      field: "model",
      message: "OpenAI Sora video API is retired. Choose xAI Grok Imagine Video or Google Veo / Gemini Omni.",
    });
  }
  const refs = args.referenceImages?.length ?? 0;
  if (capability && refs > capability.maxReferenceImages) {
    issues.push({
      code: "too_many_references",
      field: "referenceImages",
      message: `This model accepts at most ${capability.maxReferenceImages} reference images.`,
    });
  }
  if (
    refs > 0 &&
    capability?.r2vMaxResolution &&
    args.resolution &&
    args.resolution.toLowerCase() === "1080p" &&
    capability.r2vMaxResolution.toLowerCase() === "720p"
  ) {
    issues.push({
      code: "r2v_resolution_cap",
      field: "resolution",
      message: "Reference-to-video on this model is capped at 720p.",
    });
  }
  const keyframes: ReadonlyArray<MediaVideoKeyframe> = args.keyframes ?? [];
  if (keyframes.length > 0) {
    const duration = args.durationSeconds ?? 8;
    const seenSlots = new Set<number>();
    for (const kf of keyframes) {
      if (!Number.isFinite(kf.timestampSeconds) || kf.timestampSeconds < 0 || kf.timestampSeconds > duration) {
        issues.push({
          code: "keyframe_out_of_range",
          field: "keyframes",
          message: `Keyframe at ${kf.timestampSeconds}s is outside 0-${duration}s.`,
        });
        continue;
      }
      const slot = Math.round(kf.timestampSeconds * 3);
      if (seenSlots.has(slot)) {
        issues.push({
          code: "keyframe_grid_collision",
          field: "keyframes",
          message: "Keyframes must be separated by at least 1/3 second.",
        });
      }
      seenSlots.add(slot);
    }
  }
  const pathIssue = validateMediaOutputPath(args.outputPath);
  if (pathIssue) issues.push(pathIssue);
  return issues;
}

export function formatMediaDuration(durationMs: number | null | undefined): string {
  if (typeof durationMs !== "number" || !Number.isFinite(durationMs) || durationMs <= 0) {
    return "";
  }
  const totalSeconds = Math.round(durationMs / 1000);
  const mins = Math.floor(totalSeconds / 60);
  const secs = totalSeconds % 60;
  if (mins === 0) return `${secs}s`;
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

export function formatMediaDimensions(
  width: number | null | undefined,
  height: number | null | undefined,
): string {
  if (typeof width === "number" && width > 0 && typeof height === "number" && height > 0) {
    return `${width}x${height}`;
  }
  return "";
}

export function formatMediaProviderLabel(
  provider: string | null | undefined,
  model: string | null | undefined,
): string {
  const p = provider?.trim();
  const m = model?.trim();
  if (p && m) return `${p} · ${m}`;
  return m || p || "";
}

/**
 * Known causes of a failed generation, for one plain localized sentence (each UI maps a kind to its own copy and keeps
 * the raw text as a smaller second line). Null when the cause is not one of these.
 */
export type MediaGenerationErrorKind = "missing_key" | "auth" | "rate_limit" | "safety" | "timeout" | "network" | "upstream";

const ERROR_CODE_KINDS: Readonly<Record<string, MediaGenerationErrorKind>> = {
  auth_missing: "missing_key",
  content_policy_refused: "safety",
  quota_exceeded: "rate_limit",
  upstream_timeout: "timeout",
  provider_error: "upstream",
  circuit_open: "upstream",
  no_host: "network",
};

function errorText(err: unknown): string {
  if (typeof err === "string") return err;
  const message = asRecord(err)?.message;
  return typeof message === "string" ? message : "";
}

/**
 * The kind of a failed request: the host's error code first (auth_missing, content_policy_refused, quota_exceeded,
 * upstream_timeout, provider_error), then the HTTP status, then the wording of the message. Accepts a thrown error
 * object (code, status, message), a bare message string, or nothing.
 */
export function classifyMediaGenerationError(err: unknown): MediaGenerationErrorKind | null {
  const record = asRecord(err);
  const code = typeof record?.code === "string" ? record.code.trim().toLowerCase() : "";
  const byCode = ERROR_CODE_KINDS[code];
  if (byCode) return byCode;
  const text = errorText(err);
  const lower = text.toLowerCase();
  const status = typeof record?.status === "number" ? record.status : undefined;
  if (status === 429 || lower.includes("rate_limit") || lower.includes("rate limit") || lower.includes("too many requests") || lower.includes("quota") || /\b429\b/.test(lower)) {
    return "rate_limit";
  }
  if (/\b[A-Z]{2,}_(?:API_KEY|KEY)\b/.test(text) && /(missing|not set|required|no )/i.test(text)) return "missing_key";
  if (lower.includes("api key") && /(missing|not set|required|no api key)/.test(lower)) return "missing_key";
  if (status === 401 || status === 403 || lower.includes("unauthorized") || lower.includes("invalid_api_key") || lower.includes("invalid api key") || lower.includes("authentication") || /\b(401|403)\b/.test(lower)) {
    return "auth";
  }
  if (lower.includes("content_policy") || lower.includes("safety") || lower.includes("moderation") || lower.includes("policy_violation")) return "safety";
  if (status === 504 || lower.includes("timed out") || lower.includes("timeout") || lower.includes("etimedout")) return "timeout";
  if (lower.includes("econnrefused") || lower.includes("failed to fetch") || lower.includes("networkerror") || lower.includes("enotfound") || lower.includes("socket hang up")) {
    return "network";
  }
  if ((status !== undefined && status >= 500) || /\b5\d\d\b/.test(lower) || lower.includes("bad gateway") || lower.includes("service unavailable") || lower.includes("internal server error") || lower.includes("overloaded")) {
    return "upstream";
  }
  return null;
}
