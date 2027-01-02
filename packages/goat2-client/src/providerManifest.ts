// Pure helpers for unified provider login state, catalog freshness, and model capability badges.
// Shared across Web and Mobile without React, DOM, or Effect dependencies.
import type {
  CatalogFreshness,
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
  "thoughtLevel",
];

const CLOUD_PROVIDER_DRIVERS: ReadonlySet<string> = new Set([
  "claudeCloud",
  "devinCloud",
  "grokCloud",
  "codexCloud",
  "antigravityCloud",
]);

/** Matches Rust `crates/goat2-host-core/src/core/commands/thread_change.rs::takes_additional_workspace_roots`. */
const ADDITIONAL_WORKSPACE_FOLDER_DRIVERS: ReadonlySet<string> = new Set([
  "codex",
  "claudeAgent",
  "antigravity",
  "acpRegistry",
  "muse",
  "opencode",
  "aside",
]);

const PROVIDER_DISPLAY_LABELS_LOWER: ReadonlyMap<string, string> = new Map<string, string>([
  ["codex", "Codex"],
  ["claudeagent", "Claude"],
  ["claude", "Claude"],
  ["claudecloud", "Claude Cloud"],
  ["grok", "Grok"],
  ["fx", "fx"],
  ["antigravity", "Antigravity"],
  ["agy", "Antigravity"],
  ["aside", "Aside"],
  ["opencode", "OpenCode"],
  ["muse", "Muse Code"],
  ["pi", "Pi"],
  ["omo", "OmO"],
  ["mhc", "mhc"],
  ["acpregistry", "ACP Registry"],
  ["devincloud", "Devin Cloud"],
  ["devin", "Devin Cloud"],
  ["cursor", "Cursor"],
  ["cursorcloud", "Cursor"],
  ["gemini", "Gemini CLI"],
  ["gemini-cli", "Gemini CLI"],
  ["geminicli", "Gemini CLI"],
]);

const CLOUD_IAM_AUTH_TYPES: ReadonlySet<string> = new Set([
  "bedrock",
  "amazonbedrock",
  "vertex",
  "vertex-ai",
  "foundry",
  "gcp",
]);

const BYOK_API_KEY_AUTH_TYPES: ReadonlySet<string> = new Set([
  "apikey",
  "api_key",
  "api-key",
  "gemini-api-key",
  "xai_api_key",
  "env_var",
]);

const ENTERPRISE_GATEWAY_AUTH_TYPES: ReadonlySet<string> = new Set([
  "gateway",
  "enterprise",
  "agent-platform",
]);

const SUBSCRIPTION_OAUTH_AUTH_TYPES: ReadonlySet<string> = new Set([
  "chatgpt",
  "oauth",
  "oauth-personal",
  "oauth-business",
  "claude.ai",
  "claude_ai",
]);

const DEFAULT_BYOK_DRIVERS: ReadonlySet<string> = new Set([
  "opencode",
  "pi",
  "omo",
  "mhc",
]);

function deriveProviderAuthSource(
  driver: string | undefined,
  auth: ServerProviderEntry["probe"]["auth"],
): ServerProviderEntry["probe"]["auth"]["source"] {
  if (auth.source !== undefined) return auth.source;
  const kind = auth.type?.trim().toLowerCase() ?? "";
  const label = auth.label?.trim().toLowerCase() ?? "";
  if (
    CLOUD_IAM_AUTH_TYPES.has(kind) ||
    label.includes("bedrock") ||
    label.includes("vertex") ||
    label.includes("foundry")
  ) {
    return "cloud_iam";
  }
  if (BYOK_API_KEY_AUTH_TYPES.has(kind) || label.includes("api key")) {
    return "byok_api_key";
  }
  if (ENTERPRISE_GATEWAY_AUTH_TYPES.has(kind) || auth.endpoint !== undefined) {
    return "enterprise_gateway";
  }
  if (SUBSCRIPTION_OAUTH_AUTH_TYPES.has(kind) || auth.email !== undefined) {
    return "subscription_oauth";
  }
  if (auth.status === "authenticated") {
    return driver !== undefined && DEFAULT_BYOK_DRIVERS.has(driver)
      ? "byok_api_key"
      : "subscription_oauth";
  }
  return undefined;
}

/**
 * Derive the canonical 5-state login status for a provider entry, preferring the host-computed
 * `capabilityManifest.loginState` / `probe.auth.loginState` and falling back cleanly on older hosts
 * with exact parity to Rust `crates/goat2-host-engines/src/providers/capability_manifest.rs::derive_login_state`.
 */
export function resolveProviderLoginState(
  entry: Pick<ServerProviderEntry, "probe" | "capabilityManifest"> & { readonly driver?: string | undefined },
): ProviderLoginState {
  const fromManifest = entry.capabilityManifest?.loginState;
  if (fromManifest !== undefined) return fromManifest;
  const fromAuth = entry.probe.auth.loginState;
  if (fromAuth !== undefined) return fromAuth;
  const probe = entry.probe;
  if (!probe.installed || probe.cli === "missing") return "not_installed";
  const source = deriveProviderAuthSource(entry.driver, probe.auth);
  if (probe.auth.status === "authenticated") {
    return source === "byok_api_key" ? "api_key" : "signed_in";
  }
  if (probe.auth.planRequired === true) {
    return "signed_in";
  }
  if (probe.auth.status === "unauthenticated" || probe.auth.expired === true || probe.auth.action !== undefined) {
    return "logged_out";
  }
  if (probe.status === "error") return "error";
  if (probe.status === "ready") {
    return source === "byok_api_key" ? "api_key" : "signed_in";
  }
  return "logged_out";
}

export function resolveCatalogFreshness(entry: Pick<ServerProviderEntry, "probe" | "capabilityManifest">): CatalogFreshness {
  if (entry.capabilityManifest?.catalogFreshness !== undefined) return entry.capabilityManifest.catalogFreshness;
  if (entry.probe.catalogFreshness !== undefined) return entry.probe.catalogFreshness;
  if (entry.probe.status === "ready" && entry.probe.models.length > 0) return "live";
  return entry.probe.models.length > 0 ? "curated_fallback" : "live";
}

export function isProviderReadyForSelection(entry: Pick<ServerProviderEntry, "enabled" | "probe" | "capabilityManifest">): boolean {
  if (!entry.enabled) return false;
  const login = resolveProviderLoginState(entry);
  return (login === "signed_in" || login === "api_key") && entry.probe.status !== "error" && entry.probe.status !== "disabled";
}

/**
 * Whether this provider entry supports configuring `autoCompactWindow` via `setProviderInstance`:
 * true when the host entry already advertises `autoCompactWindow` (or its config key), or on
 * `claudeAgent` where the host allows setting it from its unset Auto default.
 */
export function supportsAutoCompactWindow(
  entry:
    | {
        readonly driver?: string | undefined;
        readonly config?: ReadonlyArray<string> | undefined;
        readonly autoCompactWindow?: number | undefined;
      }
    | null
    | undefined,
): boolean {
  if (!entry) return false;
  return (
    entry.autoCompactWindow !== undefined ||
    entry.config?.includes("autoCompactWindow") === true ||
    entry.driver === "claudeAgent"
  );
}

/**
 * Whether a provider supports forking threads — either natively (`canForkThread` / `supportsFork`)
 * or portably via full-thread handoff summary (matching Rust `crates/goat2-host-ports/src/core/fork/source.rs`).
 */
export function supportsProviderFork(
  entry: {
    readonly capabilities?: ServerProviderEntry["capabilities"] | undefined;
    readonly capabilityManifest?: ServerProviderEntry["capabilityManifest"] | undefined;
  },
): boolean {
  if (entry.capabilityManifest?.supportsFork === true) return true;
  if (entry.capabilities?.threads?.canForkThread === true) return true;
  const ctx = entry.capabilities?.context;
  return Boolean(
    ctx?.acceptsSyntheticUserContext &&
    ctx?.canConsumeHandoffSummaries &&
    ctx?.supportsFullThreadHandoff,
  );
}

/** Whether a provider entry supports Plan mode, preferring live `planMode` and falling back to `capabilityManifest`. */
export function supportsProviderPlanMode(
  entry:
    | {
        readonly planMode?: ServerProviderEntry["planMode"] | undefined;
        readonly capabilityManifest?: ServerProviderEntry["capabilityManifest"] | undefined;
      }
    | null
    | undefined,
): boolean {
  return entry?.planMode?.supported ?? entry?.capabilityManifest?.supportsPlanMode ?? false;
}

/** Whether a provider entry runs in the cloud, preferring `capabilities.sessions.executionLocation`. */
export function isCloudProviderEntry(
  entry: {
    readonly driver: string;
    readonly capabilities?: ServerProviderEntry["capabilities"] | undefined;
  },
): boolean {
  return entry.capabilities?.sessions?.executionLocation === "cloud" || CLOUD_PROVIDER_DRIVERS.has(entry.driver);
}

/** Whether a provider driver can attach additional workspace folders (matches host `takes_additional_workspace_roots`). */
export function supportsAdditionalWorkspaceFolders(
  entryOrDriver: Pick<ServerProviderEntry, "driver"> | string | null | undefined,
): boolean {
  const driver = typeof entryOrDriver === "string" ? entryOrDriver : entryOrDriver?.driver;
  return typeof driver === "string" && ADDITIONAL_WORKSPACE_FOLDER_DRIVERS.has(driver);
}

/** Canonical human-readable display label for a known provider driver, or null when unrecognized. */
export function knownProviderDisplayLabel(driver: string): string | null {
  const trimmed = driver.trim();
  if (trimmed.length === 0) return null;
  return PROVIDER_DISPLAY_LABELS_LOWER.get(trimmed.toLowerCase()) ?? null;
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
  const rounded = Math.round(tokens);
  return rounded > 0 ? `${rounded}` : null;
}

export type ModelModality = "image" | "video" | "audio" | "pdf";

export interface ModelEffortOption {
  readonly id: string;
  readonly label: string;
  readonly isDefault: boolean;
}

export interface ModelCapabilitySummary {
  readonly contextLabel: string | null;
  readonly maxOutputLabel: string | null;
  readonly modalities: ReadonlyArray<ModelModality>;
  readonly hasImage: boolean;
  readonly hasVideo: boolean;
  readonly hasAudio: boolean;
  readonly hasPdf: boolean;
  readonly hasFast: boolean;
  readonly hasReasoning: boolean;
  readonly hasWebSearch: boolean;
  readonly hasMultiAgent: boolean;
  readonly isRetiring: boolean;
  readonly upgradeTargetSlug: string | null;
  readonly effortOptions: ReadonlyArray<ModelEffortOption>;
  readonly defaultEffortId: string | null;
}

const FAST_SERVICE_TIER_IDS: ReadonlySet<string> = new Set([
  "fast",
  "ultrafast",
  "priority",
]);

const FAST_SPEED_TIER_IDS: ReadonlySet<string> = new Set([
  "fast",
  "ultrafast",
]);

const REASONING_OPTION_IDS_LOWER: ReadonlySet<string> = new Set(
  PROVIDER_REASONING_OPTION_IDS.map((id) => id.toLowerCase()),
);

function hasFastSpeedTier(tiers: ReadonlyArray<string> | null | undefined): boolean {
  return (
    Array.isArray(tiers) &&
    tiers.some(
      (tier) =>
        typeof tier === "string" &&
        FAST_SPEED_TIER_IDS.has(tier.trim().toLowerCase()),
    )
  );
}

export type ModelCapabilitySummaryInput = {
  readonly capabilities:
    | (NonNullable<ServerProviderModel["capabilities"]> & {
        readonly additionalSpeedTiers?: ReadonlyArray<string> | null | undefined;
      })
    | null
    | undefined;
  readonly optionDescriptors?: NonNullable<ServerProviderModel["capabilities"]>["optionDescriptors"] | null | undefined;
  readonly options?: NonNullable<ServerProviderModel["capabilities"]>["optionDescriptors"] | null | undefined;
  readonly supportsReasoningEffort?: boolean | null | undefined;
  readonly additionalSpeedTiers?: ReadonlyArray<string> | null | undefined;
};

export function summarizeModelCapabilities(model: ModelCapabilitySummaryInput): ModelCapabilitySummary {
  const caps = model.capabilities;
  const descriptors = caps?.optionDescriptors ?? model.optionDescriptors ?? model.options ?? [];
  const reasoningDescriptor = descriptors.find(
    (d): d is Extract<(typeof descriptors)[number], { type: "select" }> =>
      d.type === "select" &&
      (d.role === "reasoning" || REASONING_OPTION_IDS_LOWER.has(d.id.toLowerCase())),
  );
  const effortOptions: Array<ModelEffortOption> = reasoningDescriptor
    ? reasoningDescriptor.options
        .filter(
          (option) =>
            !reasoningDescriptor.promptInjectedValues?.includes(option.id) &&
            !(
              reasoningDescriptor.id.toLowerCase() === "reasoningeffort" &&
              option.id.toLowerCase() === "persistent"
            ),
        )
        .map((option) => ({
          id: option.id,
          label: option.label,
          isDefault: option.isDefault === true,
        }))
    : [];
  const currentEffort = reasoningDescriptor?.currentValue?.trim();
  const defaultEffortId =
    effortOptions.length === 0
      ? null
      : (currentEffort
          ? effortOptions.find((option) => option.id.toLowerCase() === currentEffort.toLowerCase())?.id
          : undefined) ??
        effortOptions.find((option) => option.isDefault)?.id ??
        null;

  const hasFast =
    caps?.supportsFastMode === true ||
    hasFastSpeedTier(model.additionalSpeedTiers) ||
    hasFastSpeedTier(caps?.additionalSpeedTiers) ||
    descriptors.some(
      (d) =>
        (d.type === "boolean" && d.id.toLowerCase() === "fastmode") ||
        (d.type === "select" &&
          (d.id.toLowerCase() === "servicetier" || d.id.toLowerCase() === "speed") &&
          d.options.some((o) => FAST_SERVICE_TIER_IDS.has(o.id.trim().toLowerCase()))) ||
        (d.type === "select" &&
          d.id.toLowerCase() === "additionalspeedtiers" &&
          d.options.some((o) => FAST_SPEED_TIER_IDS.has(o.id.trim().toLowerCase()))),
    );
  const hasReasoning =
    caps?.supportsReasoning === true ||
    model.supportsReasoningEffort === true ||
    effortOptions.length > 0 ||
    reasoningDescriptor !== undefined ||
    descriptors.some((d) => d.type === "boolean" && d.id.toLowerCase() === "thinking");

  const hasImage = caps?.inputModalities?.image === true;
  const hasVideo = caps?.inputModalities?.video === true || caps?.videoInput != null;
  const hasAudio = caps?.inputModalities?.audio === true || caps?.audioInput != null;
  const hasPdf = caps?.inputModalities?.pdf === true;
  const modalities: Array<ModelModality> = [];
  if (hasImage) modalities.push("image");
  if (hasVideo) modalities.push("video");
  if (hasAudio) modalities.push("audio");
  if (hasPdf) modalities.push("pdf");

  const retirementAt: unknown = caps?.retirementAt;
  const isRetiring =
    (typeof retirementAt === "string" && retirementAt.trim().length > 0) ||
    (typeof retirementAt === "number" && Number.isFinite(retirementAt) && retirementAt > 0);
  const upgradeTargetSlug =
    typeof caps?.upgradeTargetSlug === "string" && caps.upgradeTargetSlug.trim().length > 0
      ? caps.upgradeTargetSlug.trim()
      : null;

  return {
    contextLabel: formatContextWindowTokens(caps?.contextWindowTokens),
    maxOutputLabel: formatContextWindowTokens(caps?.maxOutputTokens),
    modalities,
    hasImage,
    hasVideo,
    hasAudio,
    hasPdf,
    hasFast,
    hasReasoning,
    hasWebSearch: caps?.supportsWebSearch === true,
    hasMultiAgent: caps?.supportsMultiAgent === true,
    isRetiring,
    upgradeTargetSlug,
    effortOptions,
    defaultEffortId,
  };
}
