// Provider entry sanitizing shared by every client that reads a host "providers" frame: the web host feed
// (apps/web/src/providers/sanitize.ts), the web v1 seam (apps/web/src/providerPort.ts). One malformed entry or blank optional string (such as
// probe.version: "") must never drop the other providers. Each helper names every field it drops in `dropped`, so
// the caller logs one warning per entry (droppedProviderFieldsWarning). Pure: no React, Effect, DOM or console.
//
// Links a client may open (auth.action.url, setup.documentationUrl) pass safeHttpUrl: http(s) only, no credentials.
// The phone used to keep any non-blank string there (javascript:, file:); the web never did.
import type {
  AcpRegistryUrlAuthAction,
  CatalogFreshness,
  ModelInputModalities,
  ModelOutputModalities,
  ProviderAuthSource,
  ProviderCapabilityManifest,
  ProviderLoginState,
  ProviderModelSource,
  ProviderOptionChoice,
  ProviderOptionDescriptor,
  ProviderSetup,
  RuntimeMode,
  ServerProviderAuth,
  ServerProviderCli,
  ServerProviderModel,
  ServerProviderSkill,
  ServerProviderSlashCommand,
  ServerProviderWorkspaceSnapshot,
  SkillSource,
} from "@goat2/contracts-rs";
import { mergeHarnessIds, parseHarnessId, parseWireSkillSource } from "./composerCatalogRpc.ts";
import { safeHttpUrl } from "./safeHttpUrl.ts";

export type DroppedProviderFields = string[];

export const isProviderRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** The trimmed string, or undefined for a non-string or a blank one. */
export const trimNonEmpty = (value: unknown): string | undefined => {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
};

/** An instance id safe to print: control characters folded, at most 64 characters, "<unknown>" when missing. */
export function formatProviderInstanceIdForLog(raw: unknown): string {
  const trimmed = trimNonEmpty(raw);
  if (trimmed === undefined) return "<unknown>";
  const cleaned = trimmed.replace(/[\u0000-\u001f\u007f]+/g, " ");
  return cleaned.length > 64 ? `${cleaned.slice(0, 64)}…` : cleaned;
}

/** The field path an Effect Schema decode error names ("probe.status"), never the rejected value; "entry" otherwise. */
export function providerSchemaErrorField(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  const pathMatch = /at\s+\[([^\]]+)\]/.exec(message);
  if (pathMatch?.[1]) {
    const cleaned = pathMatch[1]
      .split(",")
      .map((part) => part.trim().replace(/^["']|["']$/g, ""))
      .filter((part) => part.length > 0)
      .join(".");
    if (cleaned.length > 0) return cleaned;
  }
  return "entry";
}

/** The one warning for an entry that lost optional fields, or null when it lost none. */
export function droppedProviderFieldsWarning(instanceId: unknown, dropped: ReadonlyArray<string>): string | null {
  if (dropped.length === 0) return null;
  const label = formatProviderInstanceIdForLog(instanceId);
  return `[goat2] Dropped invalid optional field(s) on provider ${label} (${[...new Set(dropped)].join(", ")})`;
}

/** `string | null`: a non-blank string trimmed; a blank or non-string value becomes null and is recorded. */
export function sanitizeNullableString(raw: unknown, field: string, dropped: DroppedProviderFields): string | null {
  if (raw === null || raw === undefined) return null;
  const trimmed = trimNonEmpty(raw);
  if (trimmed === undefined) {
    dropped.push(field);
    return null;
  }
  return trimmed;
}

/** `string | undefined`: a non-blank string trimmed; a blank or non-string value is dropped and recorded. */
export function sanitizeOptionalString(raw: unknown, field: string, dropped: DroppedProviderFields): string | undefined {
  if (raw === undefined) return undefined;
  const trimmed = trimNonEmpty(raw);
  if (trimmed === undefined) {
    dropped.push(field);
    return undefined;
  }
  return trimmed;
}

function sanitizeOptionalBoolean(raw: unknown, field: string, dropped: DroppedProviderFields): boolean | undefined {
  if (raw === undefined) return undefined;
  if (typeof raw === "boolean") return raw;
  dropped.push(field);
  return undefined;
}

/** Trimmed non-blank strings of an optional list; undefined when none is left. A bad list or item is recorded. */
function sanitizeOptionalStringList(raw: unknown, field: string, dropped: DroppedProviderFields): string[] | undefined {
  if (raw === undefined) return undefined;
  if (!Array.isArray(raw)) {
    dropped.push(field);
    return undefined;
  }
  const cleaned = raw.map(trimNonEmpty).filter((value): value is string => value !== undefined);
  if (cleaned.length !== raw.length) dropped.push(field);
  return cleaned.length > 0 ? cleaned : undefined;
}

/** Sanitizes each item, keeping the ones that survive. */
export function sanitizeProviderList<T>(
  raw: ReadonlyArray<unknown>,
  sanitize: (item: unknown, dropped: DroppedProviderFields) => T | null,
  dropped: DroppedProviderFields,
): T[] {
  const out: T[] = [];
  for (const item of raw) {
    const sanitized = sanitize(item, dropped);
    if (sanitized !== null) out.push(sanitized);
  }
  return out;
}

const PROVIDER_CLI_STATES: ReadonlySet<string> = new Set<ServerProviderCli>(["present", "missing", "none"]);

/** probe.cli: one of the known states; anything else is dropped and recorded. */
export function sanitizeProviderCli(raw: unknown, dropped: DroppedProviderFields): ServerProviderCli | undefined {
  if (raw === undefined) return undefined;
  if (typeof raw === "string" && PROVIDER_CLI_STATES.has(raw)) return raw as ServerProviderCli;
  dropped.push("cli");
  return undefined;
}

/** entry.setup: both booleans required; documentationUrl kept only as a safe http(s) link. */
export function sanitizeProviderSetup(raw: unknown, dropped: DroppedProviderFields): ProviderSetup | undefined {
  if (raw === undefined) return undefined;
  if (!isProviderRecord(raw) || typeof raw.canAuthenticate !== "boolean" || typeof raw.canInstall !== "boolean") {
    dropped.push("setup");
    return undefined;
  }
  let documentationUrl: string | undefined;
  if (raw.documentationUrl !== undefined) {
    const safe = safeHttpUrl(raw.documentationUrl);
    if (safe === null) dropped.push("setup.documentationUrl");
    else documentationUrl = safe;
  }
  return {
    canAuthenticate: raw.canAuthenticate,
    canInstall: raw.canInstall,
    ...(documentationUrl !== undefined ? { documentationUrl } : {}),
  };
}

function sanitizeAuthAction(raw: unknown, dropped: DroppedProviderFields): AcpRegistryUrlAuthAction | undefined {
  if (raw === undefined) return undefined;
  if (!isProviderRecord(raw)) {
    dropped.push("auth.action");
    return undefined;
  }
  const elicitationId = trimNonEmpty(raw.elicitationId);
  const url = safeHttpUrl(raw.url);
  const message = trimNonEmpty(raw.message);
  if (elicitationId === undefined || url === null || message === undefined) {
    dropped.push("auth.action");
    return undefined;
  }
  const createdAt = sanitizeOptionalString(raw.createdAt, "auth.action.createdAt", dropped);
  const expiresAt = sanitizeOptionalString(raw.expiresAt, "auth.action.expiresAt", dropped);
  return {
    elicitationId,
    url,
    message,
    ...(createdAt !== undefined ? { createdAt } : {}),
    ...(expiresAt !== undefined ? { expiresAt } : {}),
  };
}

const PROVIDER_LOGIN_STATES: ReadonlySet<string> = new Set<ProviderLoginState>([
  "signed_in",
  "api_key",
  "logged_out",
  "not_installed",
  "error",
]);

const PROVIDER_AUTH_SOURCES: ReadonlySet<string> = new Set<ProviderAuthSource>([
  "subscription_oauth",
  "byok_api_key",
  "cloud_iam",
  "enterprise_gateway",
  "local_offline",
]);

const CATALOG_FRESHNESS_STATES: ReadonlySet<string> = new Set<CatalogFreshness>([
  "live",
  "cached",
  "curated_fallback",
]);

function sanitizeOptionalPositiveInt(
  raw: unknown,
  field: string,
  dropped: DroppedProviderFields,
): number | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (typeof raw === "number" && Number.isSafeInteger(raw) && raw > 0) return raw;
  dropped.push(field);
  return undefined;
}

export function sanitizeCatalogFreshness(
  raw: unknown,
  dropped: DroppedProviderFields,
): CatalogFreshness | undefined {
  if (raw === undefined) return undefined;
  if (typeof raw === "string" && CATALOG_FRESHNESS_STATES.has(raw)) {
    return raw as CatalogFreshness;
  }
  dropped.push("catalogFreshness");
  return undefined;
}

export function sanitizeProviderCapabilityManifest(
  raw: unknown,
  dropped: DroppedProviderFields,
): ProviderCapabilityManifest | undefined {
  if (raw === undefined) return undefined;
  if (!isProviderRecord(raw)) {
    dropped.push("capabilityManifest");
    return undefined;
  }
  const loginState =
    typeof raw.loginState === "string" && PROVIDER_LOGIN_STATES.has(raw.loginState)
      ? (raw.loginState as ProviderLoginState)
      : undefined;
  let authSource: ProviderAuthSource | undefined;
  if (raw.authSource !== undefined && raw.authSource !== null) {
    if (typeof raw.authSource === "string" && PROVIDER_AUTH_SOURCES.has(raw.authSource)) {
      authSource = raw.authSource as ProviderAuthSource;
    } else {
      dropped.push("capabilityManifest.authSource");
    }
  }
  const planTier =
    raw.planTier === null ? undefined : sanitizeOptionalString(raw.planTier, "capabilityManifest.planTier", dropped);
  const catalogFreshness =
    typeof raw.catalogFreshness === "string" && CATALOG_FRESHNESS_STATES.has(raw.catalogFreshness)
      ? (raw.catalogFreshness as CatalogFreshness)
      : undefined;
  const booleans = [
    raw.planRequired,
    raw.supportsPlanMode,
    raw.supportsNativeCodeMode,
    raw.supportsMcpTools,
    raw.supportsSubagents,
    raw.supportsModelSwitchInSession,
    raw.supportsRuntimeModeSwitchInSession,
    raw.supportsNativeResume,
    raw.supportsActiveSteering,
    raw.supportsFork,
    raw.supportsImageInput,
    raw.supportsAudioInput,
    raw.supportsVideoInput,
    raw.supportsPdfInput,
    raw.supportsImageGeneration,
    raw.supportsVideoGeneration,
    raw.supportsWebSearch,
  ];
  if (
    loginState === undefined ||
    catalogFreshness === undefined ||
    booleans.some((value) => typeof value !== "boolean") ||
    (raw.supportedRuntimeModes !== undefined && raw.supportedRuntimeModes !== null && !Array.isArray(raw.supportedRuntimeModes))
  ) {
    dropped.push("capabilityManifest");
    return undefined;
  }
  const rawModes = Array.isArray(raw.supportedRuntimeModes) ? raw.supportedRuntimeModes : [];
  const supportedRuntimeModes: RuntimeMode[] = [];
  for (const mode of rawModes) {
    const trimmed = trimNonEmpty(mode);
    if (trimmed !== undefined) supportedRuntimeModes.push(trimmed as RuntimeMode);
  }
  if (supportedRuntimeModes.length !== rawModes.length) {
    dropped.push("capabilityManifest.supportedRuntimeModes");
  }
  const maxContextWindowTokens = sanitizeOptionalPositiveInt(
    raw.maxContextWindowTokens,
    "capabilityManifest.maxContextWindowTokens",
    dropped,
  );
  return {
    loginState,
    ...(authSource !== undefined ? { authSource } : {}),
    ...(planTier !== undefined ? { planTier } : {}),
    planRequired: raw.planRequired as boolean,
    catalogFreshness,
    supportsPlanMode: raw.supportsPlanMode as boolean,
    supportsNativeCodeMode: raw.supportsNativeCodeMode as boolean,
    supportsMcpTools: raw.supportsMcpTools as boolean,
    supportsSubagents: raw.supportsSubagents as boolean,
    supportsModelSwitchInSession: raw.supportsModelSwitchInSession as boolean,
    supportsRuntimeModeSwitchInSession: raw.supportsRuntimeModeSwitchInSession as boolean,
    supportsNativeResume: raw.supportsNativeResume as boolean,
    supportsActiveSteering: raw.supportsActiveSteering as boolean,
    supportsFork: raw.supportsFork as boolean,
    supportsImageInput: raw.supportsImageInput as boolean,
    supportsAudioInput: raw.supportsAudioInput as boolean,
    supportsVideoInput: raw.supportsVideoInput as boolean,
    supportsPdfInput: raw.supportsPdfInput as boolean,
    supportsImageGeneration: raw.supportsImageGeneration as boolean,
    supportsVideoGeneration: raw.supportsVideoGeneration as boolean,
    supportsWebSearch: raw.supportsWebSearch as boolean,
    ...(maxContextWindowTokens !== undefined ? { maxContextWindowTokens } : {}),
    supportedRuntimeModes,
  };
}

/** probe.auth without its status (each caller validates or passes the status through itself). */
export function sanitizeProviderAuthFields(
  raw: Record<string, unknown>,
  dropped: DroppedProviderFields,
): Omit<ServerProviderAuth, "status"> {
  const type = sanitizeOptionalString(raw.type, "auth.type", dropped);
  const label = sanitizeOptionalString(raw.label, "auth.label", dropped);
  const email = sanitizeOptionalString(raw.email, "auth.email", dropped);
  const profileId = sanitizeOptionalString(raw.profileId, "auth.profileId", dropped);
  const workspaceId = sanitizeOptionalString(raw.workspaceId, "auth.workspaceId", dropped);
  const endpoint = sanitizeOptionalString(raw.endpoint, "auth.endpoint", dropped);
  const action = sanitizeAuthAction(raw.action, dropped);
  const canLogout = sanitizeOptionalBoolean(raw.canLogout, "auth.canLogout", dropped);
  const subscriptionSharing = sanitizeOptionalBoolean(raw.subscriptionSharing, "auth.subscriptionSharing", dropped);
  let loginState: ProviderLoginState | undefined;
  if (raw.loginState !== undefined) {
    if (typeof raw.loginState === "string" && PROVIDER_LOGIN_STATES.has(raw.loginState)) {
      loginState = raw.loginState as ProviderLoginState;
    } else {
      dropped.push("auth.loginState");
    }
  }
  let source: ProviderAuthSource | undefined;
  if (raw.source !== undefined) {
    if (typeof raw.source === "string" && PROVIDER_AUTH_SOURCES.has(raw.source)) {
      source = raw.source as ProviderAuthSource;
    } else {
      dropped.push("auth.source");
    }
  }
  const planTier = sanitizeOptionalString(raw.planTier, "auth.planTier", dropped);
  const planRequired = sanitizeOptionalBoolean(raw.planRequired, "auth.planRequired", dropped);
  const expired = sanitizeOptionalBoolean(raw.expired, "auth.expired", dropped);
  const usesGeminiApi = sanitizeOptionalBoolean(raw.usesGeminiApi, "auth.usesGeminiApi", dropped);
  const usesStoredGeminiKey = sanitizeOptionalBoolean(raw.usesStoredGeminiKey, "auth.usesStoredGeminiKey", dropped);
  return {
    ...(type !== undefined ? { type } : {}),
    ...(label !== undefined ? { label } : {}),
    ...(email !== undefined ? { email } : {}),
    ...(action !== undefined ? { action } : {}),
    ...(canLogout !== undefined ? { canLogout } : {}),
    ...(subscriptionSharing !== undefined ? { subscriptionSharing } : {}),
    ...(profileId !== undefined ? { profileId } : {}),
    ...(workspaceId !== undefined ? { workspaceId } : {}),
    ...(endpoint !== undefined ? { endpoint } : {}),
    ...(loginState !== undefined ? { loginState } : {}),
    ...(source !== undefined ? { source } : {}),
    ...(planTier !== undefined ? { planTier } : {}),
    ...(planRequired !== undefined ? { planRequired } : {}),
    ...(expired !== undefined ? { expired } : {}),
    ...(usesGeminiApi !== undefined ? { usesGeminiApi } : {}),
    ...(usesStoredGeminiKey !== undefined ? { usesStoredGeminiKey } : {}),
  };
}

const DESCRIPTOR = "models.capabilities.optionDescriptors";

export function sanitizeProviderOptionDescriptor(
  raw: unknown,
  dropped: DroppedProviderFields,
): ProviderOptionDescriptor | null {
  if (!isProviderRecord(raw)) {
    dropped.push(DESCRIPTOR);
    return null;
  }
  const id = trimNonEmpty(raw.id);
  const label = trimNonEmpty(raw.label);
  if (id === undefined || label === undefined) {
    dropped.push(DESCRIPTOR);
    return null;
  }
  const description = sanitizeOptionalString(raw.description, `${DESCRIPTOR}.description`, dropped);
  if (raw.type === "boolean") {
    const currentValue = sanitizeOptionalBoolean(raw.currentValue, `${DESCRIPTOR}.currentValue`, dropped);
    return {
      type: "boolean",
      id,
      label,
      ...(description !== undefined ? { description } : {}),
      ...(currentValue !== undefined ? { currentValue } : {}),
    };
  }
  if (raw.type !== "select" || !Array.isArray(raw.options)) {
    dropped.push(DESCRIPTOR);
    return null;
  }
  const options: ProviderOptionChoice[] = [];
  for (const choice of raw.options) {
    const choiceId = isProviderRecord(choice) ? trimNonEmpty(choice.id) : undefined;
    const choiceLabel = isProviderRecord(choice) ? trimNonEmpty(choice.label) : undefined;
    if (!isProviderRecord(choice) || choiceId === undefined || choiceLabel === undefined) {
      dropped.push(`${DESCRIPTOR}.options`);
      continue;
    }
    const choiceDescription = sanitizeOptionalString(choice.description, `${DESCRIPTOR}.options.description`, dropped);
    options.push({
      id: choiceId,
      label: choiceLabel,
      ...(choiceDescription !== undefined ? { description: choiceDescription } : {}),
      ...(typeof choice.isDefault === "boolean" ? { isDefault: choice.isDefault } : {}),
    });
  }
  const currentValue = sanitizeOptionalString(raw.currentValue, `${DESCRIPTOR}.currentValue`, dropped);
  const promptInjectedValues = sanitizeOptionalStringList(
    raw.promptInjectedValues,
    `${DESCRIPTOR}.promptInjectedValues`,
    dropped,
  );
  return {
    type: "select",
    id,
    label,
    ...(description !== undefined ? { description } : {}),
    options,
    ...(currentValue !== undefined ? { currentValue } : {}),
    ...(promptInjectedValues !== undefined ? { promptInjectedValues } : {}),
    ...(raw.role === "reasoning" ? { role: "reasoning" as const } : {}),
  };
}

function sanitizeVideoInputCapabilities(
  raw: unknown,
  dropped: DroppedProviderFields,
): NonNullable<NonNullable<ServerProviderModel["capabilities"]>["videoInput"]> | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (!isProviderRecord(raw)) {
    dropped.push("models.capabilities.videoInput");
    return undefined;
  }
  const maxBytes = typeof raw.maxBytes === "number" && Number.isFinite(raw.maxBytes) && raw.maxBytes > 0
    ? raw.maxBytes
    : undefined;
  const maxTotalBytes =
    typeof raw.maxTotalBytes === "number" && Number.isFinite(raw.maxTotalBytes) && raw.maxTotalBytes > 0
      ? raw.maxTotalBytes
      : undefined;
  const mimeTypes = sanitizeOptionalStringList(
    raw.mimeTypes,
    "models.capabilities.videoInput.mimeTypes",
    dropped,
  );
  if (maxBytes === undefined || maxTotalBytes === undefined || mimeTypes === undefined || mimeTypes.length === 0) {
    dropped.push("models.capabilities.videoInput");
    return undefined;
  }
  return { maxBytes, maxTotalBytes, mimeTypes };
}

function sanitizeAudioInputCapabilities(
  raw: unknown,
  dropped: DroppedProviderFields,
): NonNullable<NonNullable<ServerProviderModel["capabilities"]>["audioInput"]> | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (!isProviderRecord(raw)) {
    dropped.push("models.capabilities.audioInput");
    return undefined;
  }
  const maxBytes =
    typeof raw.maxBytes === "number" && Number.isSafeInteger(raw.maxBytes) && raw.maxBytes > 0
      ? raw.maxBytes
      : undefined;
  const maxTotalBytes =
    typeof raw.maxTotalBytes === "number" &&
    Number.isSafeInteger(raw.maxTotalBytes) &&
    raw.maxTotalBytes > 0
      ? raw.maxTotalBytes
      : undefined;
  const mimeTypes = sanitizeOptionalStringList(
    raw.mimeTypes,
    "models.capabilities.audioInput.mimeTypes",
    dropped,
  );
  if (maxBytes === undefined || maxTotalBytes === undefined || mimeTypes === undefined || mimeTypes.length === 0) {
    dropped.push("models.capabilities.audioInput");
    return undefined;
  }
  return { maxBytes, maxTotalBytes, mimeTypes };
}

function sanitizeInputModalities(
  raw: unknown,
  dropped: DroppedProviderFields,
): ModelInputModalities | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (!isProviderRecord(raw)) {
    dropped.push("models.capabilities.inputModalities");
    return undefined;
  }
  const image = sanitizeOptionalBoolean(raw.image, "models.capabilities.inputModalities.image", dropped);
  const audio = sanitizeOptionalBoolean(raw.audio, "models.capabilities.inputModalities.audio", dropped);
  const video = sanitizeOptionalBoolean(raw.video, "models.capabilities.inputModalities.video", dropped);
  const pdf = sanitizeOptionalBoolean(raw.pdf, "models.capabilities.inputModalities.pdf", dropped);
  if (image === undefined && audio === undefined && video === undefined && pdf === undefined) {
    return undefined;
  }
  return {
    ...(image !== undefined ? { image } : {}),
    ...(audio !== undefined ? { audio } : {}),
    ...(video !== undefined ? { video } : {}),
    ...(pdf !== undefined ? { pdf } : {}),
  };
}

function sanitizeOutputModalities(
  raw: unknown,
  dropped: DroppedProviderFields,
): ModelOutputModalities | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (!isProviderRecord(raw)) {
    dropped.push("models.capabilities.outputModalities");
    return undefined;
  }
  const text = sanitizeOptionalBoolean(raw.text, "models.capabilities.outputModalities.text", dropped);
  const imageGen = sanitizeOptionalBoolean(raw.imageGen, "models.capabilities.outputModalities.imageGen", dropped);
  const imageEdit = sanitizeOptionalBoolean(raw.imageEdit, "models.capabilities.outputModalities.imageEdit", dropped);
  const videoGen = sanitizeOptionalBoolean(raw.videoGen, "models.capabilities.outputModalities.videoGen", dropped);
  const videoEdit = sanitizeOptionalBoolean(raw.videoEdit, "models.capabilities.outputModalities.videoEdit", dropped);
  const audioRealtime = sanitizeOptionalBoolean(
    raw.audioRealtime,
    "models.capabilities.outputModalities.audioRealtime",
    dropped,
  );
  if (
    text === undefined &&
    imageGen === undefined &&
    imageEdit === undefined &&
    videoGen === undefined &&
    videoEdit === undefined &&
    audioRealtime === undefined
  ) {
    return undefined;
  }
  return {
    ...(text !== undefined ? { text } : {}),
    ...(imageGen !== undefined ? { imageGen } : {}),
    ...(imageEdit !== undefined ? { imageEdit } : {}),
    ...(videoGen !== undefined ? { videoGen } : {}),
    ...(videoEdit !== undefined ? { videoEdit } : {}),
    ...(audioRealtime !== undefined ? { audioRealtime } : {}),
  };
}

function sanitizeModelCapabilities(raw: unknown, dropped: DroppedProviderFields): ServerProviderModel["capabilities"] {
  if (raw === null || raw === undefined) return null;
  if (!isProviderRecord(raw)) {
    dropped.push("models.capabilities");
    return null;
  }
  const videoInput = sanitizeVideoInputCapabilities(raw.videoInput, dropped);
  const audioInput = sanitizeAudioInputCapabilities(raw.audioInput, dropped);
  const contextWindowTokens = sanitizeOptionalPositiveInt(
    raw.contextWindowTokens,
    "models.capabilities.contextWindowTokens",
    dropped,
  );
  const maxOutputTokens = sanitizeOptionalPositiveInt(
    raw.maxOutputTokens,
    "models.capabilities.maxOutputTokens",
    dropped,
  );
  const inputModalities = sanitizeInputModalities(raw.inputModalities, dropped);
  const outputModalities = sanitizeOutputModalities(raw.outputModalities, dropped);
  const supportsReasoning = sanitizeOptionalBoolean(
    raw.supportsReasoning,
    "models.capabilities.supportsReasoning",
    dropped,
  );
  const supportsAdaptiveThinking = sanitizeOptionalBoolean(
    raw.supportsAdaptiveThinking,
    "models.capabilities.supportsAdaptiveThinking",
    dropped,
  );
  const supportsFastMode = sanitizeOptionalBoolean(
    raw.supportsFastMode,
    "models.capabilities.supportsFastMode",
    dropped,
  );
  const supportsWebSearch = sanitizeOptionalBoolean(
    raw.supportsWebSearch,
    "models.capabilities.supportsWebSearch",
    dropped,
  );
  const supportsMultiAgent = sanitizeOptionalBoolean(
    raw.supportsMultiAgent,
    "models.capabilities.supportsMultiAgent",
    dropped,
  );
  const retirementAt = sanitizeOptionalString(
    raw.retirementAt,
    "models.capabilities.retirementAt",
    dropped,
  );
  const upgradeTargetSlug = sanitizeOptionalString(
    raw.upgradeTargetSlug,
    "models.capabilities.upgradeTargetSlug",
    dropped,
  );
  let optionDescriptors: ProviderOptionDescriptor[] | undefined;
  if (raw.optionDescriptors !== undefined) {
    if (Array.isArray(raw.optionDescriptors)) {
      optionDescriptors = sanitizeProviderList(
        raw.optionDescriptors,
        sanitizeProviderOptionDescriptor,
        dropped,
      );
    } else {
      dropped.push(DESCRIPTOR);
    }
  }
  return {
    ...(optionDescriptors !== undefined ? { optionDescriptors } : {}),
    ...(videoInput !== undefined ? { videoInput } : {}),
    ...(audioInput !== undefined ? { audioInput } : {}),
    ...(contextWindowTokens !== undefined ? { contextWindowTokens } : {}),
    ...(maxOutputTokens !== undefined ? { maxOutputTokens } : {}),
    ...(inputModalities !== undefined ? { inputModalities } : {}),
    ...(outputModalities !== undefined ? { outputModalities } : {}),
    ...(supportsReasoning !== undefined ? { supportsReasoning } : {}),
    ...(supportsAdaptiveThinking !== undefined ? { supportsAdaptiveThinking } : {}),
    ...(supportsFastMode !== undefined ? { supportsFastMode } : {}),
    ...(supportsWebSearch !== undefined ? { supportsWebSearch } : {}),
    ...(supportsMultiAgent !== undefined ? { supportsMultiAgent } : {}),
    ...(retirementAt !== undefined ? { retirementAt } : {}),
    ...(upgradeTargetSlug !== undefined ? { upgradeTargetSlug } : {}),
  };
}

/** One model: slug and isCustom required; a blank name falls back to the slug. */
export function sanitizeProviderModel(raw: unknown, dropped: DroppedProviderFields): ServerProviderModel | null {
  if (!isProviderRecord(raw)) {
    dropped.push("models");
    return null;
  }
  const slug = trimNonEmpty(raw.slug);
  if (slug === undefined) {
    dropped.push("models.slug");
    return null;
  }
  if (typeof raw.isCustom !== "boolean") {
    dropped.push("models.isCustom");
    return null;
  }
  const trimmedName = trimNonEmpty(raw.name);
  if (trimmedName === undefined) dropped.push("models.name");
  const shortName = sanitizeOptionalString(raw.shortName, "models.shortName", dropped);
  const subProvider = sanitizeOptionalString(raw.subProvider, "models.subProvider", dropped);
  const aliases = sanitizeOptionalStringList(raw.aliases, "models.aliases", dropped);
  const capabilities = sanitizeModelCapabilities(raw.capabilities, dropped);
  return {
    slug,
    name: trimmedName ?? slug,
    ...(shortName !== undefined ? { shortName } : {}),
    ...(subProvider !== undefined ? { subProvider } : {}),
    ...(aliases !== undefined ? { aliases } : {}),
    ...(raw.badge === "new" ? { badge: "new" as const } : {}),
    isCustom: raw.isCustom,
    ...(typeof raw.isDefault === "boolean" ? { isDefault: raw.isDefault } : {}),
    ...(typeof raw.isLegacy === "boolean" ? { isLegacy: raw.isLegacy } : {}),
    ...(typeof raw.supportsTextGeneration === "boolean" ? { supportsTextGeneration: raw.supportsTextGeneration } : {}),
    capabilities,
  };
}

export function sanitizeProviderModelSource(
  raw: unknown,
  dropped: DroppedProviderFields,
): ProviderModelSource | null {
  if (!isProviderRecord(raw)) {
    dropped.push("providerSources");
    return null;
  }
  const id = trimNonEmpty(raw.id);
  const label = trimNonEmpty(raw.label);
  if (id === undefined || label === undefined) {
    dropped.push("providerSources");
    return null;
  }
  if (typeof raw.available !== "boolean") {
    dropped.push("providerSources.available");
    return null;
  }
  const status = sanitizeOptionalString(raw.status, "providerSources.status", dropped);
  let remainingPercent: number | undefined;
  if (raw.remainingPercent !== undefined && raw.remainingPercent !== null) {
    if (typeof raw.remainingPercent === "number" && Number.isFinite(raw.remainingPercent)) {
      remainingPercent = Math.max(0, Math.min(100, Math.round(raw.remainingPercent)));
    } else {
      dropped.push("providerSources.remainingPercent");
    }
  }
  return {
    id,
    label,
    available: raw.available,
    ...(status !== undefined ? { status } : {}),
    ...(remainingPercent !== undefined ? { remainingPercent } : {}),
  };
}

export function sanitizeProviderSlashCommand(
  raw: unknown,
  dropped: DroppedProviderFields,
): ServerProviderSlashCommand | null {
  if (!isProviderRecord(raw)) {
    dropped.push("slashCommands");
    return null;
  }
  const name = trimNonEmpty(raw.name);
  if (name === undefined) {
    dropped.push("slashCommands.name");
    return null;
  }
  const description = sanitizeOptionalString(raw.description, "slashCommands.description", dropped);
  let hint: string | undefined;
  if (raw.input !== undefined) {
    if (isProviderRecord(raw.input)) hint = sanitizeOptionalString(raw.input.hint, "slashCommands.input.hint", dropped);
    else dropped.push("slashCommands.input");
  }
  return {
    name,
    ...(description !== undefined ? { description } : {}),
    ...(hint !== undefined ? { input: { hint } } : {}),
  };
}

/** The skill's harness metadata. A source kind from a newer host reads as `agents` without a warning. */
function sanitizeSkillHarnessFields(
  raw: Record<string, unknown>,
  dropped: DroppedProviderFields,
): Pick<ServerProviderSkill, "source" | "harnessId" | "alsoIn" | "alsoInHarnesses"> {
  const source = parseWireSkillSource(raw.source) ?? undefined;
  if (source === undefined && raw.source !== undefined) dropped.push("skills.source");
  const harnessId = parseHarnessId(raw.harnessId);
  if (harnessId === undefined && raw.harnessId !== undefined) dropped.push("skills.harnessId");
  if (raw.alsoIn !== undefined && !Array.isArray(raw.alsoIn)) dropped.push("skills.alsoIn");
  const alsoIn = [...new Set((Array.isArray(raw.alsoIn) ? raw.alsoIn : []).map(parseWireSkillSource))].filter(
    (item): item is SkillSource => item !== null && item !== source,
  );
  if (raw.alsoInHarnesses !== undefined && !Array.isArray(raw.alsoInHarnesses)) dropped.push("skills.alsoInHarnesses");
  const alsoInHarnesses = mergeHarnessIds(harnessId, raw.alsoInHarnesses);
  return {
    ...(source !== undefined ? { source } : {}),
    ...(harnessId !== undefined ? { harnessId } : {}),
    ...(alsoIn.length > 0 ? { alsoIn } : {}),
    ...(alsoInHarnesses.length > 0 ? { alsoInHarnesses } : {}),
  };
}

export function sanitizeProviderSkill(raw: unknown, dropped: DroppedProviderFields): ServerProviderSkill | null {
  if (!isProviderRecord(raw)) {
    dropped.push("skills");
    return null;
  }
  const name = trimNonEmpty(raw.name);
  const path = trimNonEmpty(raw.path);
  if (name === undefined || path === undefined) {
    dropped.push("skills");
    return null;
  }
  if (typeof raw.enabled !== "boolean") {
    dropped.push("skills.enabled");
    return null;
  }
  const description = sanitizeOptionalString(raw.description, "skills.description", dropped);
  const scope = sanitizeOptionalString(raw.scope, "skills.scope", dropped);
  const displayName = sanitizeOptionalString(raw.displayName, "skills.displayName", dropped);
  const shortDescription = sanitizeOptionalString(raw.shortDescription, "skills.shortDescription", dropped);
  const pluginName = sanitizeOptionalString(raw.pluginName, "skills.pluginName", dropped);
  const aliases = sanitizeOptionalStringList(raw.aliases, "skills.aliases", dropped);
  return {
    name,
    path,
    enabled: raw.enabled,
    ...(description !== undefined ? { description } : {}),
    ...(scope !== undefined ? { scope } : {}),
    ...(displayName !== undefined ? { displayName } : {}),
    ...(shortDescription !== undefined ? { shortDescription } : {}),
    ...(typeof raw.userInvocationOnly === "boolean" ? { userInvocationOnly: raw.userInvocationOnly } : {}),
    ...(typeof raw.userInvocable === "boolean" ? { userInvocable: raw.userInvocable } : {}),
    ...sanitizeSkillHarnessFields(raw, dropped),
    ...(pluginName !== undefined ? { pluginName } : {}),
    ...(aliases !== undefined ? { aliases } : {}),
  };
}

export function sanitizeProviderWorkspaceSnapshot(
  raw: unknown,
  dropped: DroppedProviderFields,
): ServerProviderWorkspaceSnapshot | null {
  if (!isProviderRecord(raw)) {
    dropped.push("workspaceSnapshots");
    return null;
  }
  const cwd = trimNonEmpty(raw.cwd);
  const checkedAt = trimNonEmpty(raw.checkedAt);
  if (cwd === undefined || checkedAt === undefined) {
    dropped.push("workspaceSnapshots");
    return null;
  }
  return {
    cwd,
    checkedAt,
    slashCommands: Array.isArray(raw.slashCommands)
      ? sanitizeProviderList(raw.slashCommands, sanitizeProviderSlashCommand, dropped)
      : [],
    ...(typeof raw.slashCommandsPending === "boolean" ? { slashCommandsPending: raw.slashCommandsPending } : {}),
    skills: Array.isArray(raw.skills) ? sanitizeProviderList(raw.skills, sanitizeProviderSkill, dropped) : [],
  };
}
