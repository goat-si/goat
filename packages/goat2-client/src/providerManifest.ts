// Pure helpers for unified provider login state, catalog freshness, and model capability badges.
// Shared across Web and Mobile without React, DOM, or Effect dependencies.
import type {
  CatalogFreshness,
  ProviderAuthSource,
  ProviderCapabilityManifest,
  ProviderLoginState,
  ServerProviderEntry,
  ServerProviderModel,
} from "@goat2/contracts-rs";

export const PROVIDER_REASONING_OPTION_IDS: ReadonlyArray<string> = [
  "reasoningEffort",
  "effort",
  "reasoning",
  "variant",
  "reasoning_effort",
  "thinking",
  "thinking_level",
  "thinkingLevel",
  "thought_level",
];

/**
 * Derive the canonical 5-state login status for a provider entry, preferring the host-computed
 * `capabilityManifest.loginState` / `probe.auth.loginState` and falling back cleanly on older hosts.
 */
export function resolveProviderLoginState(entry: Pick<ServerProviderEntry, "probe" | "capabilityManifest">): ProviderLoginState {
  const fromManifest = entry.capabilityManifest?.loginState;
  if (fromManifest !== undefined) return fromManifest;
  const fromAuth = entry.probe.auth.loginState;
  if (fromAuth !== undefined) return fromAuth;
  const probe = entry.probe;
  if (!probe.installed || probe.cli === "missing") return "not_installed";
  if (probe.auth.status === "unauthenticated" || probe.auth.expired === true || probe.auth.action !== undefined) {
    return "logged_out";
  }
  if (probe.auth.status === "authenticated") {
    const authType = probe.auth.type?.toLowerCase() ?? "";
    const isApiKey =
      probe.auth.source === "byok_api_key" ||
      probe.auth.source === "cloud_iam" ||
      authType.includes("api") ||
      authType === "bedrock" ||
      authType === "vertex" ||
      authType === "foundry";
    return isApiKey ? "api_key" : "signed_in";
  }
  if (probe.status === "error") return "error";
  return "logged_out";
}

export function resolveProviderAuthSource(entry: Pick<ServerProviderEntry, "probe" | "capabilityManifest">): ProviderAuthSource | undefined {
  if (entry.capabilityManifest?.authSource !== undefined) return entry.capabilityManifest.authSource;
  if (entry.probe.auth.source !== undefined) return entry.probe.auth.source;
  const login = resolveProviderLoginState(entry);
  if (login === "api_key") return "byok_api_key";
  if (login === "signed_in") return "subscription_oauth";
  return undefined;
}

export function resolveCatalogFreshness(entry: Pick<ServerProviderEntry, "probe" | "capabilityManifest">): CatalogFreshness {
  if (entry.capabilityManifest?.catalogFreshness !== undefined) return entry.capabilityManifest.catalogFreshness;
  if (entry.probe.catalogFreshness !== undefined) return entry.probe.catalogFreshness;
  return entry.probe.status === "ready" && entry.probe.models.length > 0 ? "live" : "curated_fallback";
}

export function isProviderReadyForSelection(entry: Pick<ServerProviderEntry, "enabled" | "probe" | "capabilityManifest">): boolean {
  if (!entry.enabled) return false;
  const login = resolveProviderLoginState(entry);
  return (login === "signed_in" || login === "api_key") && entry.probe.status !== "error" && entry.probe.status !== "disabled";
}

/** Format a context window size into a compact typographic badge ("1M", "512K", "200K"). */
export function formatContextWindowTokens(tokens: number | undefined | null): string | null {
  if (typeof tokens !== "number" || !Number.isFinite(tokens) || tokens <= 0) return null;
  if (tokens >= 1_000_000) {
    // Round binary 1_048_576 (1 MiB tokens) cleanly to "1M" and 2_097_152 to "2M".
    const millions = tokens >= 1_048_576 && tokens % 1_048_576 === 0
      ? tokens / 1_048_576
      : tokens / 1_000_000;
    return Number.isInteger(millions) ? `${millions}M` : `${millions.toFixed(1).replace(/\.0$/, "")}M`;
  }
  if (tokens >= 1_000) {
    const k = tokens % 1_000 !== 0 && tokens % 1_024 === 0 ? tokens / 1_024 : Math.round(tokens / 1_000);
    return `${k}K`;
  }
  return `${Math.round(tokens)}`;
}

export interface ModelCapabilitySummary {
  readonly contextLabel: string | null;
  readonly hasImage: boolean;
  readonly hasVideo: boolean;
  readonly hasAudio: boolean;
  readonly hasPdf: boolean;
  readonly hasFast: boolean;
  readonly hasReasoning: boolean;
  readonly hasWebSearch: boolean;
  readonly hasMultiAgent: boolean;
  readonly isRetiring: boolean;
}

export function summarizeModelCapabilities(model: Pick<ServerProviderModel, "capabilities">): ModelCapabilitySummary {
  const caps = model.capabilities;
  const descriptors = caps?.optionDescriptors ?? [];
  const hasFast =
    caps?.supportsFastMode === true ||
    descriptors.some(
      (d) =>
        (d.type === "boolean" && d.id === "fastMode") ||
        (d.type === "select" &&
          d.id === "serviceTier" &&
          d.options.some((o) => o.id === "fast" || o.id === "ultrafast")),
    );
  const hasReasoning =
    caps?.supportsReasoning === true ||
    descriptors.some(
      (d) =>
        d.type === "select" &&
        (d.role === "reasoning" || PROVIDER_REASONING_OPTION_IDS.includes(d.id)),
    );
  return {
    contextLabel: formatContextWindowTokens(caps?.contextWindowTokens),
    hasImage: caps?.inputModalities?.image === true,
    hasVideo: caps?.inputModalities?.video === true || caps?.videoInput !== undefined,
    hasAudio: caps?.inputModalities?.audio === true || caps?.audioInput !== undefined,
    hasPdf: caps?.inputModalities?.pdf === true,
    hasFast,
    hasReasoning,
    hasWebSearch: caps?.supportsWebSearch === true,
    hasMultiAgent: caps?.supportsMultiAgent === true,
    isRetiring: typeof caps?.retirementAt === "string" && caps.retirementAt.trim().length > 0,
  };
}

export function summarizeProviderManifest(entry: ServerProviderEntry): ProviderCapabilityManifest {
  if (entry.capabilityManifest !== undefined) return entry.capabilityManifest;
  const loginState = resolveProviderLoginState(entry);
  const authSource = resolveProviderAuthSource(entry);
  const catalogFreshness = resolveCatalogFreshness(entry);
  let maxContextWindowTokens: number | undefined;
  let supportsImageInput = false;
  let supportsVideoInput = false;
  let supportsAudioInput = false;
  let supportsPdfInput = false;
  let supportsImageGeneration = false;
  let supportsVideoGeneration = false;
  let supportsWebSearch = false;
  for (const model of entry.probe.models) {
    const summary = summarizeModelCapabilities(model);
    if (summary.hasImage) supportsImageInput = true;
    if (summary.hasVideo) supportsVideoInput = true;
    if (summary.hasAudio) supportsAudioInput = true;
    if (summary.hasPdf) supportsPdfInput = true;
    if (summary.hasWebSearch) supportsWebSearch = true;
    if (model.capabilities?.outputModalities?.imageGen === true) supportsImageGeneration = true;
    if (model.capabilities?.outputModalities?.videoGen === true) supportsVideoGeneration = true;
    const ctx = model.capabilities?.contextWindowTokens;
    if (typeof ctx === "number" && ctx > (maxContextWindowTokens ?? 0)) {
      maxContextWindowTokens = ctx;
    }
  }
  return {
    loginState,
    ...(authSource !== undefined ? { authSource } : {}),
    ...(entry.probe.auth.planTier !== undefined ? { planTier: entry.probe.auth.planTier } : {}),
    planRequired: entry.probe.auth.planRequired === true,
    catalogFreshness,
    supportsPlanMode: entry.planMode?.supported === true,
    supportsNativeCodeMode:
      entry.driver === "codex" ||
      entry.driver === "opencode" ||
      entry.driver === "opencode2" ||
      entry.driver === "pi",
    supportsMcpTools: entry.capabilities.tools.supportsMcpTools === true,
    supportsSubagents: entry.capabilities.subagents.supportsSubagents === true,
    supportsModelSwitchInSession: entry.capabilities.sessions.supportsModelSwitchInSession === true,
    supportsRuntimeModeSwitchInSession: entry.capabilities.sessions.supportsRuntimeModeSwitchInSession === true,
    supportsNativeResume: entry.capabilities.turns.supportsNativeResume === true,
    supportsActiveSteering: entry.capabilities.turns.supportsActiveSteering === true,
    supportsFork: entry.capabilities.threads.canForkThread === true,
    supportsImageInput,
    supportsAudioInput,
    supportsVideoInput,
    supportsPdfInput,
    supportsImageGeneration,
    supportsVideoGeneration,
    supportsWebSearch,
    ...(maxContextWindowTokens !== undefined ? { maxContextWindowTokens } : {}),
    supportedRuntimeModes: ["approval-required", "auto-accept-edits", "auto", "full-access"],
  };
}
