export interface VideoInputCapabilitiesLike {
  readonly maxBytes: number;
  readonly maxTotalBytes: number;
  readonly mimeTypes: ReadonlyArray<string>;
}

export interface VideoCapableModelLike {
  readonly slug: string;
  readonly aliases?: ReadonlyArray<string> | undefined;
  readonly isDefault?: boolean | undefined;
  readonly capabilities?:
    | { readonly videoInput?: VideoInputCapabilitiesLike | undefined }
    | null
    | undefined;
}

export type VideoDeliveryReason =
  | "native"
  | "unsupported-model"
  | "unsupported-format"
  | "too-large";

export interface VideoDeliveryStatus {
  readonly mode: "native" | "path-only";
  readonly reason: VideoDeliveryReason;
  readonly maxBytes: number | null;
}

function normalizeVideoMimeForComparison(mimeType: string): string {
  const base = mimeType.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  if (base === "video/x-m4v") return "video/mp4";
  if (base === "video/mov") return "video/quicktime";
  if (base === "video/avi") return "video/x-msvideo";
  return base;
}

/** Resolve the active model's advertised video input capabilities, honoring model aliases and default fallback. */
export function resolveModelVideoInput(
  models: ReadonlyArray<VideoCapableModelLike> | null | undefined,
  selectedModelId: string | null | undefined,
): VideoInputCapabilitiesLike | null {
  if (!models || models.length === 0) return null;
  const trimmed = selectedModelId?.trim();
  const matched = trimmed
    ? (models.find((m) => m.slug === trimmed || m.aliases?.includes(trimmed)) ??
      (trimmed.endsWith("-default") ? models.find((m) => m.isDefault === true) : undefined))
    : models.find((m) => m.isDefault === true);
  return matched?.capabilities?.videoInput ?? null;
}

/** Classify whether a single video attachment will be sent natively or as a saved file path. */
export function classifyVideoDelivery(
  videoInput: VideoInputCapabilitiesLike | null,
  attachment: { readonly mimeType: string; readonly sizeBytes?: number | undefined },
): VideoDeliveryStatus {
  if (!videoInput) {
    return { mode: "path-only", reason: "unsupported-model", maxBytes: null };
  }
  const canonical = normalizeVideoMimeForComparison(attachment.mimeType);
  const supported = videoInput.mimeTypes.some((m) => m.toLowerCase() === canonical);
  if (!supported) {
    return { mode: "path-only", reason: "unsupported-format", maxBytes: videoInput.maxBytes };
  }
  if (typeof attachment.sizeBytes === "number" && attachment.sizeBytes <= 0) {
    return { mode: "path-only", reason: "unsupported-format", maxBytes: videoInput.maxBytes };
  }
  if (typeof attachment.sizeBytes === "number" && attachment.sizeBytes > videoInput.maxBytes) {
    return { mode: "path-only", reason: "too-large", maxBytes: videoInput.maxBytes };
  }
  return { mode: "native", reason: "native", maxBytes: videoInput.maxBytes };
}
