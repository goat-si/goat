import { formatMediaProviderLabel } from "@goat2/client";
import type { SafeGTFn } from "../../i18n/safeGT";

export interface MobileMediaCapabilitiesLookup {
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

const RAW_JSON_OR_STACK = /^\s*[{[]|\n\s*at\s+\S+|\bHTTP\s+\d{3}\b/i;
const RAW_CODE_TOKEN = /^[a-z][a-z0-9_.:-]{2,}$/;
const RAW_ENV_SECRET = /\b[A-Z]{2,}_(?:API_KEY|KEY|TOKEN|SECRET)\b/;

export function formatMobileProviderName(
  provider: string | null | undefined,
  capabilities?: MobileMediaCapabilitiesLookup | null,
): string {
  const raw = provider?.trim();
  if (!raw) return "";
  const capMatch = capabilities?.providers?.find((p) => p.provider === raw);
  if (capMatch?.displayName) return capMatch.displayName;
  return PROVIDER_DISPLAY_NAMES[raw.toLowerCase()] ?? raw;
}

export function formatMobileModelDisplayName(
  provider: string | null | undefined,
  modelId: string | null | undefined,
  capabilities?: MobileMediaCapabilitiesLookup | null,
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

export function formatMobileMediaModelLabel(
  provider: string | null | undefined,
  modelId: string | null | undefined,
  capabilities?: MobileMediaCapabilitiesLookup | null,
): string {
  const providerName = formatMobileProviderName(provider, capabilities);
  const modelName = formatMobileModelDisplayName(provider, modelId, capabilities);
  if (providerName && modelName && modelName.toLowerCase().includes(providerName.toLowerCase())) {
    return modelName;
  }
  return formatMediaProviderLabel(providerName, modelName);
}

export function formatMobileRatioDescriptor(
  ratio: string | null | undefined,
  gt: SafeGTFn,
): string | null {
  switch (ratio?.trim()) {
    case "1:1":
      return gt("Square");
    case "16:9":
      return gt("Widescreen");
    case "9:16":
      return gt("Vertical");
    case "4:3":
      return gt("Classic");
    case "3:4":
    case "2:3":
    case "4:5":
      return gt("Portrait");
    case "3:2":
    case "5:4":
      return gt("Landscape");
    case "21:9":
      return gt("Cinema");
    default:
      return null;
  }
}

export function sanitizeMobileMediaError(
  raw: string | null | undefined,
  fallback: string,
  gt: SafeGTFn,
): string {
  const text = raw?.trim();
  if (!text) return fallback;
  const lower = text.toLowerCase();
  if (
    lower.includes("rate_limit") ||
    lower.includes("rate limit") ||
    lower.includes("too many requests") ||
    /\b429\b/.test(lower)
  ) {
    return gt("Too many requests. Please wait a moment and try again.");
  }
  if (
    RAW_ENV_SECRET.test(text) ||
    lower.includes("unauthorized") ||
    lower.includes("invalid_api_key") ||
    lower.includes("invalid api key") ||
    lower.includes("authentication") ||
    /\b(401|403)\b/.test(lower)
  ) {
    return gt("Authentication failed. Check your provider account or API key.");
  }
  if (
    lower.includes("econnrefused") ||
    lower.includes("failed to fetch") ||
    lower.includes("networkerror") ||
    lower.includes("enotfound") ||
    lower.includes("socket hang up")
  ) {
    return gt("Could not reach the host. Check your connection and try again.");
  }
  if (
    lower.includes("content_policy") ||
    lower.includes("safety") ||
    lower.includes("moderation") ||
    lower.includes("policy_violation")
  ) {
    return gt("The request was blocked by safety filters. Try adjusting your prompt.");
  }
  if (lower.includes("timed out") || lower.includes("timeout") || lower.includes("etimedout")) {
    return gt("The request timed out. Please try again.");
  }
  if (RAW_JSON_OR_STACK.test(text) || RAW_CODE_TOKEN.test(text)) {
    return fallback;
  }
  return text.length > 220 ? `${text.slice(0, 217)}…` : text;
}
