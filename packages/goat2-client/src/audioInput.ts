import { audioMimeType } from "./shared/audio.ts";

export interface AudioInputCapabilitiesLike {
  readonly maxBytes: number;
  readonly maxTotalBytes: number;
  readonly mimeTypes: ReadonlyArray<string>;
}

export interface AudioCapableModelLike {
  readonly slug: string;
  readonly aliases?: ReadonlyArray<string> | undefined;
  readonly isDefault?: boolean | undefined;
  readonly capabilities?:
    | { readonly audioInput?: AudioInputCapabilitiesLike | undefined }
    | null
    | undefined;
}

export type AudioDeliveryReason =
  | "native"
  | "unsupported-model"
  | "unsupported-format"
  | "too-large";

export interface AudioDeliveryStatus {
  readonly mode: "native" | "path-only";
  readonly reason: AudioDeliveryReason;
  readonly maxBytes: number | null;
}

function normalizeAudioMimeForComparison(mimeType: string): string {
  const canonical = audioMimeType({ name: "", mimeType });
  if (canonical !== null) return canonical;
  return mimeType.split(";", 1)[0]?.trim().toLowerCase() ?? "";
}

/** Resolve the active model's advertised audio input capabilities, honoring aliases and default fallback. */
export function resolveModelAudioInput(
  models: ReadonlyArray<AudioCapableModelLike> | null | undefined,
  selectedModelId: string | null | undefined,
): AudioInputCapabilitiesLike | null {
  if (!models || models.length === 0) return null;
  const trimmed = selectedModelId?.trim();
  const matched = trimmed
    ? (models.find((m) => m.slug === trimmed || m.aliases?.includes(trimmed)) ??
      (trimmed.endsWith("-default") ? models.find((m) => m.isDefault === true) : undefined))
    : models.find((m) => m.isDefault === true);
  return matched?.capabilities?.audioInput ?? null;
}

/** Classify whether a single audio attachment will be sent natively or as a saved file path. */
export function classifyAudioDelivery(
  audioInput: AudioInputCapabilitiesLike | null,
  attachment: { readonly mimeType: string; readonly sizeBytes?: number | undefined },
): AudioDeliveryStatus {
  if (!audioInput) {
    return { mode: "path-only", reason: "unsupported-model", maxBytes: null };
  }
  const canonical = normalizeAudioMimeForComparison(attachment.mimeType);
  const supported = audioInput.mimeTypes.some((m) => m.toLowerCase() === canonical);
  if (!supported) {
    return { mode: "path-only", reason: "unsupported-format", maxBytes: audioInput.maxBytes };
  }
  if (typeof attachment.sizeBytes === "number" && attachment.sizeBytes <= 0) {
    return { mode: "path-only", reason: "unsupported-format", maxBytes: audioInput.maxBytes };
  }
  if (typeof attachment.sizeBytes === "number" && attachment.sizeBytes > audioInput.maxBytes) {
    return { mode: "path-only", reason: "too-large", maxBytes: audioInput.maxBytes };
  }
  return { mode: "native", reason: "native", maxBytes: audioInput.maxBytes };
}
