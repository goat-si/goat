import type { ReactNode } from "react";
import type {
  RuntimeMode,
  SlackAuthMode,
  SlackBotBinding,
  SlackChannelScope,
  SlackConnectionConfig,
  SlackConnectionStatus,
  SlackDeliveryError,
  SlackLeaseState,
} from "@goat2/contracts-rs";
import type { Dot } from "../providers/view.ts";
import { webT, type WebTranslationKey, type WebTranslationVars } from "../i18n/index.ts";
import { SETTINGS_SLACK_PATH } from "./SettingsMode.tsx";

export type {
  RuntimeMode,
  SlackAuthMode,
  SlackBotBinding,
  SlackChannelScope,
  SlackConnectionConfig,
  SlackConnectionStatus,
  SlackDeliveryError,
  SlackLeaseState,
};

export type SlackUnlinkedRuntimeMode = RuntimeMode;
export type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export { SETTINGS_SLACK_PATH };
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
  readonly headerLead?: ReactNode | undefined;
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

export interface SlackActionFeedback {
  readonly tone: "neutral" | "error";
  readonly text: string;
}

export interface SlackFormSessionState {
  readonly connectionId: string | null;
  readonly baselineOverride: EditableSettings | null;
  readonly baselineOverrideConfigKey: string | null;
  readonly draft: EditableSettings | null;
  readonly creds: TypedCredentials;
  readonly revealed: RevealState;
  readonly signingSecretToggled: boolean | null;
  readonly bindingsToggled: boolean | null;
  readonly confirmClear: boolean;
  readonly channelInput: string;
  readonly channelInputError: string | null;
  readonly bindingChannelInput: string;
  readonly bindingBotInput: string | null;
  readonly bindingError: string | null;
  readonly saveError: string | null;
  readonly saveStatus: string | null;
  readonly actionFeedback: SlackActionFeedback | null;
  readonly linkCode: SlackLinkCodeResult | null;
  readonly linkCodeError: string | null;
  readonly unlinkError: string | null;
}

export function createEmptySlackSession(
  connectionId: string | null,
  preservedSaveStatus: string | null = null,
): SlackFormSessionState {
  return {
    connectionId,
    baselineOverride: null,
    baselineOverrideConfigKey: null,
    draft: null,
    creds: EMPTY_CREDS,
    revealed: EMPTY_REVEALED,
    signingSecretToggled: null,
    bindingsToggled: null,
    confirmClear: false,
    channelInput: "",
    channelInputError: null,
    bindingChannelInput: "",
    bindingBotInput: null,
    bindingError: null,
    saveError: null,
    saveStatus: preservedSaveStatus,
    actionFeedback: null,
    linkCode: null,
    linkCodeError: null,
    unlinkError: null,
  };
}

const SLACK_CHANNEL_ID_PATTERN = /^[CG][A-Z0-9]{8,31}$/;
const RAW_TOKEN_PATTERN = /\b(?:xapp|xoxb|xoxp|xoxe|xoxa)-/i;

export const STATUS_META: Readonly<
  Record<SlackConnectionStatus, { readonly dot: Dot; readonly labelKey: WebTranslationKey }>
> = {
  disabled: { dot: "grey", labelKey: "settings.slack.status.disabled" },
  connecting: { dot: "amber", labelKey: "settings.slack.status.connecting" },
  connected: { dot: "green", labelKey: "settings.slack.status.connected" },
  reconnecting: { dot: "amber", labelKey: "settings.slack.status.reconnecting" },
  error: { dot: "red", labelKey: "settings.slack.status.error" },
};

const CONNECTION_ERROR_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  token_revoked: "settings.slack.error.tokenRevoked",
  app_uninstalled: "settings.slack.error.appUninstalled",
  invalid_token: "settings.slack.error.invalidToken",
  missing_token: "settings.slack.error.missingToken",
  owner_missing: "settings.slack.error.ownerMissing",
  workspace_mismatch: "settings.slack.error.workspaceMismatch",
  lease_conflict: "settings.slack.error.leaseConflict",
};

export const UNLINKED_MODE_OPTIONS: ReadonlyArray<{
  readonly value: RuntimeMode;
  readonly labelKey: WebTranslationKey;
}> = [
  { value: "approval-required", labelKey: "settings.slack.unlinkedLimit.mode.approvalRequired" },
  { value: "auto-accept-edits", labelKey: "settings.slack.unlinkedLimit.mode.autoAcceptEdits" },
  { value: "auto", labelKey: "settings.slack.unlinkedLimit.mode.auto" },
  { value: "full-access", labelKey: "settings.slack.unlinkedLimit.mode.fullAccess" },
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

export const SCOPE_OPTIONS: ReadonlyArray<{
  readonly value: SlackChannelScope;
  readonly labelKey: WebTranslationKey;
}> = [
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

export function formatSlackConnectionError(
  lastError: string | null | undefined,
  translate: WebTranslate = webT,
): string | null {
  const trimmed = lastError?.trim();
  if (!trimmed) return null;
  const knownKey = CONNECTION_ERROR_KEYS[trimmed];
  if (knownKey) return translate(knownKey);
  if (RAW_TOKEN_PATTERN.test(trimmed)) {
    return translate("settings.slack.error.redacted");
  }
  return trimmed;
}

export function formatSlackDeliveryError(
  error: SlackDeliveryError | null | undefined,
  translate: WebTranslate = webT,
): string | null {
  if (!error) return null;
  const channel = error.channelId?.trim() || translate("settings.slack.delivery.fallbackChannel");
  switch (error.code) {
    case "not_in_channel":
      return translate("settings.slack.delivery.notInChannel", { channel });
    case "channel_not_found":
      return translate("settings.slack.delivery.channelNotFound", { channel });
    case "invalid_auth":
    case "token_revoked":
      return translate("settings.slack.delivery.invalidAuth");
    case "rate_limited":
      return translate("settings.slack.delivery.rateLimited");
    case "timeout":
    case "network":
      return translate("settings.slack.delivery.network");
    default:
      return translate("settings.slack.delivery.other", { channel, code: error.code });
  }
}

export function formatSlackPingFeedback(
  result: SlackPingResult,
  translate: WebTranslate = webT,
): {
  readonly tone: "neutral" | "error";
  readonly text: string;
} {
  if (!result.ok) {
    return {
      tone: "error",
      text: result.message?.trim() || translate("settings.slack.ping.failed"),
    };
  }
  const base =
    result.latencyMs !== undefined
      ? translate("settings.slack.ping.connectedLatency", { ms: result.latencyMs })
      : result.message?.trim() || translate("settings.slack.ping.succeeded");
  const parts = [
    base,
    result.teamName ? translate("settings.slack.ping.workspace", { teamName: result.teamName }) : null,
    result.botUserId ? translate("settings.slack.ping.bot", { botUserId: result.botUserId }) : null,
  ].filter((part): part is string => part !== null);
  return { tone: "neutral", text: parts.join(", ") };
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
  translate: WebTranslate = webT,
): string | null {
  const appToken = creds.appToken.trim();
  const botToken = creds.botToken.trim();
  if (appToken.length > 0 && !appToken.startsWith("xapp-")) {
    return translate("settings.slack.validation.appTokenPrefix");
  }
  if (botToken.length > 0 && !botToken.startsWith("xoxb-")) {
    return translate("settings.slack.validation.botTokenPrefix");
  }
  if (draft.enabled && !((appToken.length > 0 || config?.hasAppToken) && (botToken.length > 0 || config?.hasBotToken))) {
    return translate("settings.slack.validation.tokensRequired");
  }
  if (draft.channelScope === "listed" && draft.allowedChannelIds.length === 0) {
    return translate("settings.slack.validation.channelRequired");
  }
  for (const channelId of draft.allowedChannelIds) {
    if (!isValidSlackChannelId(channelId)) {
      return translate("settings.slack.validation.invalidAllowlistChannel", { channelId });
    }
  }
  if (draft.botBindings.length > SLACK_BOT_BINDING_LIMIT) {
    return translate("settings.slack.validation.bindingLimit", { limit: SLACK_BOT_BINDING_LIMIT });
  }
  const seen = new Set<string>();
  for (const binding of draft.botBindings) {
    if (!isValidSlackChannelId(binding.channelId)) {
      return translate("settings.slack.validation.invalidBindingChannel", { channelId: binding.channelId });
    }
    if (seen.has(binding.channelId)) {
      return translate("settings.slack.validation.duplicateBindingChannel", { channelId: binding.channelId });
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
  translate: WebTranslate = webT,
): { readonly ok: true; readonly next: readonly string[] } | { readonly ok: false; readonly error: string } {
  const parts = rawInput.split(/[\s,]+/).map(normalizeSlackChannelId).filter((p) => p.length > 0);
  if (parts.length === 0) return { ok: false, error: translate("settings.slack.validation.enterChannelId") };
  const invalid = parts.filter((p) => !isValidSlackChannelId(p));
  if (invalid.length > 0) {
    return {
      ok: false,
      error: translate("settings.slack.validation.channelPrefix", { invalid: invalid.join(", ") }),
    };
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
  translate: WebTranslate = webT,
): { readonly ok: true; readonly next: readonly SlackBotBinding[] } | { readonly ok: false; readonly error: string } {
  if (existing.length >= SLACK_BOT_BINDING_LIMIT) {
    return {
      ok: false,
      error: translate("settings.slack.validation.maxBindings", { limit: SLACK_BOT_BINDING_LIMIT }),
    };
  }
  const channelId = normalizeSlackChannelId(rawChannelId);
  const botId = (availableBots && availableBots.length > 0 ? rawBotId || availableBots[0]?.id || "" : rawBotId).trim();
  if (!isValidSlackChannelId(channelId)) {
    return { ok: false, error: translate("settings.slack.validation.validChannelId") };
  }
  if (botId.length === 0) {
    return { ok: false, error: translate("settings.slack.validation.chooseBotId") };
  }
  if (existing.some((item) => item.channelId === channelId)) {
    return { ok: false, error: translate("settings.slack.validation.channelAlreadyBound", { channelId }) };
  }
  return { ok: true, next: [...existing, { channelId, botId }] };
}
