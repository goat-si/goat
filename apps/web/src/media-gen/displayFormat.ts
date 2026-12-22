// Media Studio display formatting helpers: eliminate raw provider IDs, raw model slugs,
// raw aspect ratio tokens, and raw technical error dumps on Web surfaces.
import { classifyMediaGenerationError, formatMediaProviderLabel, type MediaGenerationErrorKind } from "@goat2/client";
import type { WebTranslationKey } from "../i18n/index.ts";

export interface MediaCapabilitiesLookup {
  readonly models?: ReadonlyArray<{
    readonly provider: string;
    readonly modelId: string;
    readonly displayName: string;
  }> | undefined;
  readonly providers?: ReadonlyArray<{
    readonly provider: string;
    readonly displayName: string;
  }> | undefined;
}

const PROVIDER_DISPLAY_NAMES: Readonly<Record<string, string>> = {
  openai: "OpenAI",
  google: "Google Gemini",
  xai: "xAI",
  codex_cli: "Codex (ChatGPT)",
  antigravity_cli: "Antigravity (Gemini)",
  grok_cli: "Grok",
};

const RATIO_LABEL_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  "1:1": "mediaGen.ratio.square",
  "16:9": "mediaGen.ratio.widescreen",
  "9:16": "mediaGen.ratio.vertical",
  "4:3": "mediaGen.ratio.classic",
  "3:4": "mediaGen.ratio.portrait",
  "3:2": "mediaGen.ratio.landscape",
  "2:3": "mediaGen.ratio.portrait",
  "4:5": "mediaGen.ratio.portrait",
  "5:4": "mediaGen.ratio.landscape",
  "21:9": "mediaGen.ratio.cinema",
};

/** Resolve a provider identifier to a user-facing brand name (never raw snake_case IDs). */
export function formatMediaProviderName(
  provider: string | null | undefined,
  capabilities?: MediaCapabilitiesLookup | null,
): string {
  const raw = provider?.trim();
  if (!raw) return "";
  const capMatch = capabilities?.providers?.find((p) => p.provider === raw);
  if (capMatch?.displayName) return capMatch.displayName;
  const known = PROVIDER_DISPLAY_NAMES[raw.toLowerCase()];
  if (known) return known;
  return raw;
}

/** Resolve a model identifier to its capability displayName when known, falling back cleanly. */
export function formatMediaModelDisplayName(
  provider: string | null | undefined,
  modelId: string | null | undefined,
  capabilities?: MediaCapabilitiesLookup | null,
): string {
  const rawModel = modelId?.trim();
  const rawProvider = provider?.trim();
  if (rawModel && capabilities?.models) {
    const exact = capabilities.models.find(
      (m) => m.modelId === rawModel && (!rawProvider || m.provider === rawProvider),
    );
    if (exact?.displayName) return exact.displayName;
    const byId = capabilities.models.find((m) => m.modelId === rawModel);
    if (byId?.displayName) return byId.displayName;
  }
  return rawModel ?? "";
}

/** Format "Provider · Model" using human display names rather than raw provider/model IDs. */
export function formatFriendlyMediaModelLabel(
  provider: string | null | undefined,
  modelId: string | null | undefined,
  capabilities?: MediaCapabilitiesLookup | null,
): string {
  const providerName = formatMediaProviderName(provider, capabilities);
  const modelName = formatMediaModelDisplayName(provider, modelId, capabilities);
  if (providerName && modelName && modelName.toLowerCase().includes(providerName.toLowerCase())) {
    return modelName;
  }
  return formatMediaProviderLabel(providerName, modelName);
}

/** Map a standard aspect ratio token to its localized orientation key, if known. */
export function mediaRatioDescriptorKey(ratio: string | null | undefined): WebTranslationKey | null {
  if (!ratio) return null;
  return RATIO_LABEL_KEYS[ratio.trim()] ?? null;
}

/** Format an aspect ratio with its localized orientation descriptor (e.g. "16:9 · Widescreen"). */
export function formatMediaRatioLabel(
  ratio: string | null | undefined,
  t: (key: WebTranslationKey) => string,
): string {
  const trimmed = ratio?.trim();
  if (!trimmed) return "";
  const key = mediaRatioDescriptorKey(trimmed);
  return key ? `${trimmed} · ${t(key)}` : trimmed;
}

const ERROR_KIND_KEYS: Readonly<Record<MediaGenerationErrorKind, WebTranslationKey>> = {
  missing_key: "mediaGen.error.missingKey",
  auth: "mediaGen.error.auth",
  rate_limit: "mediaGen.error.rateLimit",
  safety: "mediaGen.error.safety",
  timeout: "mediaGen.error.timeout",
  network: "mediaGen.error.network",
  upstream: "mediaGen.error.upstream",
};

/** The plain sentence for a known failure kind (`classifyMediaGenerationError`, `MediaPendingJob.errorKind`). */
export function mediaErrorKindMessage(kind: MediaGenerationErrorKind, t: (key: WebTranslationKey) => string): string {
  return t(ERROR_KIND_KEYS[kind]);
}

const RAW_JSON_OR_STACK = /^\s*[{[]|\n\s*at\s+\S+|\bHTTP\s+\d{3}\b/i;
const RAW_CODE_TOKEN = /^[a-z][a-z0-9_.:-]{2,}$/;
const RAW_ENV_SECRET = /\b[A-Z]{2,}_(?:API_KEY|KEY|TOKEN|SECRET)\b/;

/**
 * Turn raw provider/network error strings into clean localized user copy while keeping
 * already-readable human messages intact (e.g. "Quota exceeded").
 */
export function sanitizeMediaErrorMessage(
  raw: string | null | undefined,
  fallback: string,
  t: (key: WebTranslationKey) => string,
): string {
  const text = raw?.trim();
  if (!text) return fallback;
  const kind = classifyMediaGenerationError(text);
  if (kind) return mediaErrorKindMessage(kind, t);
  if (RAW_ENV_SECRET.test(text)) return t("mediaGen.error.auth");
  if (RAW_JSON_OR_STACK.test(text) || RAW_CODE_TOKEN.test(text)) {
    return fallback;
  }
  return text.length > 220 ? `${text.slice(0, 217)}…` : text;
}

const QUALITY_LABEL_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  auto: "mediaGen.studio.auto",
  low: "mediaGen.quality.low",
  medium: "mediaGen.quality.medium",
  high: "mediaGen.quality.high",
  standard: "mediaGen.quality.standard",
  hd: "mediaGen.quality.hd",
};

/** A quality value as people read it (Low, Medium, High); an unknown one is shown with a capital first letter. */
export function mediaQualityLabel(quality: string, t: (key: WebTranslationKey) => string): string {
  const key = QUALITY_LABEL_KEYS[quality.trim().toLowerCase()];
  if (key) return t(key);
  const trimmed = quality.trim();
  return trimmed.charAt(0).toUpperCase() + trimmed.slice(1);
}

const FORMAT_LABELS: Readonly<Record<string, string>> = { png: "PNG", jpeg: "JPEG", jpg: "JPEG", webp: "WebP", gif: "GIF", svg: "SVG" };

/** A file format's usual name (PNG, JPEG, WebP). */
export function mediaFormatLabel(format: string): string {
  return FORMAT_LABELS[format.trim().toLowerCase()] ?? format.trim().toUpperCase();
}

/** "1536 × 1024", or "About 1536 × 1024" when the host only aims for that size. Digits are never grouped. */
export function formatMediaSizeLabel(
  width: number,
  height: number,
  approximate: boolean,
  t: (key: WebTranslationKey, vars?: Readonly<Record<string, string | number>>) => string,
): string {
  const vars = { width: String(Math.round(width)), height: String(Math.round(height)) };
  return approximate ? t("mediaGen.studio.sizeAbout", vars) : t("mediaGen.studio.sizeExact", vars);
}
