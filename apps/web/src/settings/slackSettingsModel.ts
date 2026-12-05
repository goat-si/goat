import type {
  RuntimeMode,
  SlackAuthMode,
  SlackBotBinding,
  SlackChannelOp,
  SlackChannelResult,
  SlackChannelScope,
  SlackConnectionConfig,
  SlackConnectionStatus,
  SlackDeliveryError,
  SlackLeaseState,
} from "@goat2/contracts-rs";
import { webT, type WebTranslationKey } from "../i18n/index.ts";
import type { Dot } from "../providers/view.ts";

export type {
  RuntimeMode,
  SlackAuthMode,
  SlackBotBinding,
  SlackChannelOp,
  SlackChannelResult,
  SlackChannelScope,
  SlackConnectionConfig,
  SlackConnectionStatus,
  SlackDeliveryError,
  SlackLeaseState,
};

export type SlackUnlinkedRuntimeMode = RuntimeMode;

export const SETTINGS_SLACK_PATH = "/settings/slack";
export const SLACK_BOT_BINDING_LIMIT = 100;
export const DEFAULT_SLACK_AUTH_MODE: SlackAuthMode = "linked";
export const DEFAULT_SLACK_UNLINKED_RUNTIME_MODE: RuntimeMode = "approval-required";

export interface SlackCredentialsDraft {
  readonly appToken?: string | undefined;
  readonly botToken?: string | undefined;
  readonly signingSecret?: string | undefined;
  readonly clearCredentials?: boolean | undefined;
}

export interface SlackPingResult {
  readonly ok: boolean;
  readonly connectionId?: string | undefined;
  readonly status?: SlackConnectionStatus | undefined;
  readonly ready?: boolean | undefined;
  readonly hasAppToken?: boolean | undefined;
  readonly hasBotToken?: boolean | undefined;
  readonly hasSigningSecret?: boolean | undefined;
  readonly leaseActive?: boolean | undefined;
  readonly leaseSeq?: number | null | undefined;
  readonly latencyMs?: number | undefined;
  readonly teamName?: string | undefined;
  readonly botUserId?: string | undefined;
  readonly message?: string | undefined;
}

export interface SlackBotOption {
  readonly id: string;
  readonly name: string;
}

export interface SlackLinkedUser {
  readonly slackUserId: string;
  readonly displayName?: string | undefined;
  readonly goatAccountId: string;
  readonly linkedAt?: string | undefined;
}

export interface SlackLinkCodeResult {
  readonly code: string;
  readonly expiresAt: string;
}

export interface SlackSettingsSavePayload {
  readonly connectionId?: string | undefined;
  readonly enabled: boolean;
  readonly authMode: SlackAuthMode;
  readonly unlinkedRuntimeModeCeiling: RuntimeMode;
  readonly channelScope: SlackChannelScope;
  readonly allowedChannelIds: readonly string[];
  readonly botBindings: readonly SlackBotBinding[];
  readonly credentials?: SlackCredentialsDraft | undefined;
}

export interface SlackSettingsPageProps {
  readonly config: SlackConnectionConfig | null;
  readonly loading?: boolean | undefined;
  readonly loadError?: string | null | undefined;
  readonly availableBots?: ReadonlyArray<SlackBotOption> | undefined;
  readonly linkedUsers?: ReadonlyArray<SlackLinkedUser> | undefined;
  readonly onSave?: ((patch: SlackSettingsSavePayload) => Promise<void> | void) | undefined;
  readonly onTestPing?: ((connectionId: string) => Promise<SlackPingResult>) | undefined;
  readonly onReconnect?: ((connectionId: string) => Promise<void>) | undefined;
  readonly onDisconnect?: ((connectionId: string) => Promise<void>) | undefined;
  readonly onGenerateLinkCode?: ((connectionId: string) => Promise<SlackLinkCodeResult>) | undefined;
  readonly onUnlinkUser?: ((connectionId: string, slackUserId: string) => Promise<void>) | undefined;
  readonly onRetryLoad?: (() => void) | undefined;
}

export interface EditableSettings {
  readonly enabled: boolean;
  readonly authMode: SlackAuthMode;
  readonly unlinkedRuntimeModeCeiling: RuntimeMode;
  readonly channelScope: SlackChannelScope;
  readonly allowedChannelIds: readonly string[];
  readonly botBindings: readonly SlackBotBinding[];
}

export interface SlackLiveStatus {
  readonly status: SlackConnectionStatus;
  readonly lease?: SlackLeaseState | undefined;
  readonly lastError?: string | undefined;
  readonly lastDeliveryError?: SlackDeliveryError | undefined;
  readonly teamId?: string | undefined;
  readonly botUserId?: string | undefined;
}

export interface TypedCredentials {
  readonly appToken: string;
  readonly botToken: string;
  readonly signingSecret: string;
}

export type RevealState = Readonly<Record<keyof TypedCredentials, boolean>>;

export const EMPTY_CREDS: TypedCredentials = {
  appToken: "",
  botToken: "",
  signingSecret: "",
};

export const EMPTY_REVEALED: RevealState = {
  appToken: false,
  botToken: false,
  signingSecret: false,
};

const SLACK_CHANNEL_ID_PATTERN = /^[CG][A-Z0-9]{8,31}$/;
const RAW_TOKEN_PATTERN = /\b(?:xapp|xoxb|xoxp|xoxe|xoxa)-/i;

// Option tables hold catalog keys; the page translates them at render so a language switch re-renders them.
export const STATUS_META: Readonly<Record<SlackConnectionStatus, { readonly dot: Dot; readonly labelKey: WebTranslationKey }>> = {
  disabled: { dot: "grey", labelKey: "settings.slack.status.disabled" },
  connecting: { dot: "blue", labelKey: "settings.slack.status.connecting" },
  connected: { dot: "green", labelKey: "settings.slack.status.connected" },
  reconnecting: { dot: "amber", labelKey: "settings.slack.status.reconnecting" },
  error: { dot: "red", labelKey: "settings.slack.status.error" },
};

const CONNECTION_ERROR_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  token_revoked: "settings.slack.connectionError.tokenRevoked",
  app_uninstalled: "settings.slack.connectionError.appUninstalled",
  invalid_token: "settings.slack.connectionError.invalidToken",
  missing_token: "settings.slack.connectionError.missingToken",
  owner_missing: "settings.slack.connectionError.ownerMissing",
  workspace_mismatch: "settings.slack.connectionError.workspaceMismatch",
  lease_conflict: "settings.slack.connectionError.leaseConflict",
};

export const UNLINKED_MODE_OPTIONS: ReadonlyArray<{ readonly value: RuntimeMode; readonly labelKey: WebTranslationKey }> = [
  { value: "approval-required", labelKey: "settings.slack.unlinkedMode.approvalRequired" },
  { value: "auto-accept-edits", labelKey: "settings.slack.unlinkedMode.autoAcceptEdits" },
  { value: "auto", labelKey: "settings.slack.unlinkedMode.auto" },
  { value: "full-access", labelKey: "settings.slack.unlinkedMode.fullAccess" },
];

export const AUTH_MODE_OPTIONS: ReadonlyArray<{
  readonly value: SlackAuthMode;
  readonly headingKey: WebTranslationKey;
  readonly descriptionKey: WebTranslationKey;
}> = [
  {
    value: "linked",
    headingKey: "settings.slack.authMode.linked.heading",
    descriptionKey: "settings.slack.authMode.linked.description",
  },
  {
    value: "workspace",
    headingKey: "settings.slack.authMode.workspace.heading",
    descriptionKey: "settings.slack.authMode.workspace.description",
  },
];

export const SCOPE_OPTIONS: ReadonlyArray<{ readonly value: SlackChannelScope; readonly labelKey: WebTranslationKey }> = [
  { value: "all", labelKey: "settings.slack.scope.all" },
  { value: "listed", labelKey: "settings.slack.scope.listed" },
];

export function normalizeSlackChannelId(raw: string): string {
  return raw.trim().toUpperCase();
}

export function isValidSlackChannelId(channelId: string): boolean {
  return SLACK_CHANNEL_ID_PATTERN.test(channelId);
}

export function isKnownRuntimeMode(value: string): boolean {
  return UNLINKED_MODE_OPTIONS.some((option) => option.value === value);
}

export function formatSlackConnectionError(lastError: string | null | undefined): string | null {
  const trimmed = lastError?.trim();
  if (!trimmed) return null;
  const copyKey = CONNECTION_ERROR_KEYS[trimmed];
  if (copyKey) return webT(copyKey);
  if (RAW_TOKEN_PATTERN.test(trimmed)) {
    return webT("settings.slack.connectionError.credentials");
  }
  return trimmed;
}

export function formatSlackDeliveryError(error: SlackDeliveryError | null | undefined): string | null {
  if (!error) return null;
  const channel = error.channelId?.trim() || null;
  switch (error.code) {
    case "not_in_channel":
      return channel
        ? webT("settings.slack.delivery.notInChannel", { channel })
        : webT("settings.slack.delivery.notInChannelUnknown");
    case "channel_not_found":
      return channel
        ? webT("settings.slack.delivery.channelNotFound", { channel })
        : webT("settings.slack.delivery.channelNotFoundUnknown");
    case "invalid_auth":
    case "token_revoked":
      return webT("settings.slack.delivery.tokenRejected");
    case "rate_limited":
      return webT("settings.slack.delivery.rateLimited");
    case "timeout":
    case "network":
      return webT("settings.slack.delivery.connectionDropped");
    case "ambiguous":
      return webT("settings.slack.delivery.ambiguous");
    default:
      return channel
        ? webT("settings.slack.delivery.failed", { channel, code: error.code })
        : webT("settings.slack.delivery.failedUnknown", { code: error.code });
  }
}

export function formatSlackPingFeedback(result: SlackPingResult): {
  readonly tone: "neutral" | "error";
  readonly text: string;
} {
  if (!result.ok) {
    return {
      tone: "error",
      text: result.message?.trim() || webT("settings.slack.ping.failed"),
    };
  }
  const base =
    result.latencyMs !== undefined
      ? webT("settings.slack.ping.connectedIn", { ms: result.latencyMs })
      : result.message?.trim() || webT("settings.slack.ping.succeeded");
  const parts = [
    base,
    result.teamName ? webT("settings.slack.ping.workspace", { name: result.teamName }) : null,
    result.botUserId ? webT("settings.slack.ping.bot", { id: result.botUserId }) : null,
    result.leaseSeq !== undefined && result.leaseSeq !== null ? webT("settings.slack.ping.leaseSeq", { seq: result.leaseSeq }) : null,
  ].filter((part): part is string => part !== null);
  return { tone: "neutral", text: parts.join(webT("settings.slack.ping.separator")) };
}

export function baselineFromConfig(config: SlackConnectionConfig | null): EditableSettings {
  return {
    enabled: config?.enabled ?? false,
    authMode: config?.authMode ?? DEFAULT_SLACK_AUTH_MODE,
    unlinkedRuntimeModeCeiling: config?.unlinkedRuntimeModeCeiling ?? DEFAULT_SLACK_UNLINKED_RUNTIME_MODE,
    channelScope: config?.channelScope ?? "all",
    allowedChannelIds: config ? [...config.allowedChannelIds] : [],
    botBindings: config ? config.botBindings.map((item) => ({ ...item })) : [],
  };
}

export function liveStatusFromConfig(config: SlackConnectionConfig | null): SlackLiveStatus {
  return {
    status: config?.status ?? "disabled",
    lease: config?.lease,
    lastError: config?.lastError,
    lastDeliveryError: config?.lastDeliveryError,
    teamId: config?.teamId,
    botUserId: config?.botUserId,
  };
}

/**
 * Canonical key strictly over editable settings and credential presence flags.
 * Live runtime status fields (status, lease, lastError, lastDeliveryError, teamId, botUserId)
 * are intentionally excluded so status polls/events never reset unsaved edits or typed tokens.
 */
export function settingsKeyFromConfig(config: SlackConnectionConfig | null): string {
  if (!config) return "__unconfigured__";
  return JSON.stringify({
    connectionId: config.connectionId,
    enabled: config.enabled,
    authMode: config.authMode,
    unlinkedRuntimeModeCeiling: config.unlinkedRuntimeModeCeiling,
    channelScope: config.channelScope,
    allowedChannelIds: config.allowedChannelIds,
    botBindings: config.botBindings.map((item) => ({ channelId: item.channelId, botId: item.botId })),
    hasAppToken: config.hasAppToken,
    hasBotToken: config.hasBotToken,
    hasSigningSecret: config.hasSigningSecret,
  });
}

export function sameEditableSettings(a: EditableSettings, b: EditableSettings): boolean {
  if (
    a.enabled !== b.enabled ||
    a.authMode !== b.authMode ||
    a.unlinkedRuntimeModeCeiling !== b.unlinkedRuntimeModeCeiling ||
    a.channelScope !== b.channelScope ||
    a.allowedChannelIds.length !== b.allowedChannelIds.length ||
    a.botBindings.length !== b.botBindings.length
  ) {
    return false;
  }
  return (
    a.allowedChannelIds.every((id, index) => id === b.allowedChannelIds[index]) &&
    a.botBindings.every(
      (item, index) =>
        b.botBindings[index]?.channelId === item.channelId && b.botBindings[index]?.botId === item.botId,
    )
  );
}

export function hasTypedCredentials(creds: TypedCredentials): boolean {
  return (
    creds.appToken.trim().length > 0 ||
    creds.botToken.trim().length > 0 ||
    creds.signingSecret.trim().length > 0
  );
}

export function buildCredentialsPatch(creds: TypedCredentials): SlackCredentialsDraft | undefined {
  const appToken = creds.appToken.trim();
  const botToken = creds.botToken.trim();
  const signingSecret = creds.signingSecret.trim();
  if (appToken.length === 0 && botToken.length === 0 && signingSecret.length === 0) {
    return undefined;
  }
  return {
    ...(appToken.length > 0 ? { appToken } : {}),
    ...(botToken.length > 0 ? { botToken } : {}),
    ...(signingSecret.length > 0 ? { signingSecret } : {}),
  };
}

export function validateSlackSettingsDraft(
  draft: EditableSettings,
  creds: TypedCredentials,
  config: SlackConnectionConfig | null,
): string | null {
  const appToken = creds.appToken.trim();
  const botToken = creds.botToken.trim();
  if (appToken.length > 0 && !appToken.startsWith("xapp-")) {
    return webT("settings.slack.validation.appTokenPrefix");
  }
  if (botToken.length > 0 && !botToken.startsWith("xoxb-")) {
    return webT("settings.slack.validation.botTokenPrefix");
  }
  if (draft.enabled && !((appToken.length > 0 || config?.hasAppToken) && (botToken.length > 0 || config?.hasBotToken))) {
    return webT("settings.slack.validation.tokensRequired");
  }
  if (draft.channelScope === "listed" && draft.allowedChannelIds.length === 0) {
    return webT("settings.slack.validation.channelRequired");
  }
  for (const id of draft.allowedChannelIds) {
    if (!isValidSlackChannelId(id)) {
      return webT("settings.slack.validation.invalidAllowedChannel", { id });
    }
  }
  if (draft.botBindings.length > SLACK_BOT_BINDING_LIMIT) {
    return webT("settings.slack.validation.tooManyBindings", { limit: SLACK_BOT_BINDING_LIMIT });
  }
  const seen = new Set<string>();
  for (const binding of draft.botBindings) {
    if (!isValidSlackChannelId(binding.channelId)) {
      return webT("settings.slack.validation.invalidBindingChannel", { id: binding.channelId });
    }
    if (seen.has(binding.channelId)) {
      return webT("settings.slack.validation.duplicateBinding", { id: binding.channelId });
    }
    seen.add(binding.channelId);
  }
  return null;
}

export function errorMessageOf(error: unknown, fallback: string): string {
  return error instanceof Error && error.message.trim().length > 0 ? error.message.trim() : fallback;
}

export function mergeAllowedChannelIds(
  existing: readonly string[],
  rawInput: string,
): { readonly ok: true; readonly next: readonly string[] } | { readonly ok: false; readonly error: string } {
  const parts = rawInput.split(/[\s,]+/).map(normalizeSlackChannelId).filter((p) => p.length > 0);
  if (parts.length === 0) return { ok: false, error: webT("settings.slack.allowlist.enterId") };
  const invalid = parts.filter((p) => !isValidSlackChannelId(p));
  if (invalid.length > 0) {
    return { ok: false, error: webT("settings.slack.allowlist.invalidIds", { ids: invalid.join(", ") }) };
  }
  const next = [...existing];
  for (const part of parts) {
    if (!next.includes(part)) next.push(part);
  }
  return { ok: true, next };
}

export function appendBotBinding(
  existing: readonly SlackBotBinding[],
  rawChannelId: string,
  rawBotId: string,
  availableBots?: ReadonlyArray<SlackBotOption>,
): { readonly ok: true; readonly next: readonly SlackBotBinding[] } | { readonly ok: false; readonly error: string } {
  if (existing.length >= SLACK_BOT_BINDING_LIMIT) {
    return { ok: false, error: webT("settings.slack.bindings.limitReached", { limit: SLACK_BOT_BINDING_LIMIT }) };
  }
  const channelId = normalizeSlackChannelId(rawChannelId);
  const botId = (availableBots && availableBots.length > 0 ? rawBotId || availableBots[0]?.id || "" : rawBotId).trim();
  if (!isValidSlackChannelId(channelId)) {
    return { ok: false, error: webT("settings.slack.bindings.invalidChannel") };
  }
  if (botId.length === 0) {
    return { ok: false, error: webT("settings.slack.bindings.botRequired") };
  }
  if (existing.some((item) => item.channelId === channelId)) {
    return { ok: false, error: webT("settings.slack.bindings.alreadyBound", { id: channelId }) };
  }
  return { ok: true, next: [...existing, { channelId, botId }] };
}
