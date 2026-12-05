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

export const STATUS_META: Readonly<Record<SlackConnectionStatus, { readonly dot: Dot; readonly label: string }>> = {
  disabled: { dot: "grey", label: "Disabled" },
  connecting: { dot: "blue", label: "Connecting" },
  connected: { dot: "green", label: "Connected" },
  reconnecting: { dot: "amber", label: "Reconnecting" },
  error: { dot: "red", label: "Error" },
};

const CONNECTION_ERROR_COPY: Readonly<Record<string, string>> = {
  token_revoked: "Slack revoked the bot token. Enter a new bot token and save to reconnect.",
  app_uninstalled: "The Slack app was removed from the workspace. Reinstall it and save new tokens.",
  invalid_token: "Slack rejected a token. Check both the App-Level Token and Bot Token.",
  missing_token: "Add both the App-Level Token and Bot Token to connect.",
  owner_missing: "Save these settings again to re-establish connection ownership.",
  workspace_mismatch: "Slack sent events from a different workspace than the saved bot token.",
  lease_conflict: "Another host currently holds the Socket Mode lease for this connection.",
};

export const UNLINKED_MODE_OPTIONS: ReadonlyArray<{ readonly value: RuntimeMode; readonly label: string }> = [
  { value: "approval-required", label: "Approval required (Default)" },
  { value: "auto-accept-edits", label: "Auto-accept edits" },
  { value: "auto", label: "Auto" },
  { value: "full-access", label: "Full access" },
];

export const AUTH_MODE_OPTIONS: ReadonlyArray<{
  readonly value: SlackAuthMode;
  readonly heading: string;
  readonly description: string;
}> = [
  {
    value: "linked",
    heading: "Linked accounts only (Default)",
    description:
      "Only Slack users linked to a GOAT account can start or steer work. Unlinked users receive instructions to link.",
  },
  {
    value: "workspace",
    heading: "Workspace members",
    description:
      "Allows unlinked members of the connected Slack workspace to start work up to the runtime mode ceiling below.",
  },
];

export const SCOPE_OPTIONS: ReadonlyArray<{ readonly value: SlackChannelScope; readonly label: string }> = [
  { value: "all", label: "All channels the bot joins" },
  { value: "listed", label: "Selected channels only" },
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
  if (CONNECTION_ERROR_COPY[trimmed]) return CONNECTION_ERROR_COPY[trimmed];
  if (RAW_TOKEN_PATTERN.test(trimmed)) {
    return "Slack could not connect. Check your saved credentials and try reconnecting.";
  }
  return trimmed;
}

export function formatSlackDeliveryError(error: SlackDeliveryError | null | undefined): string | null {
  if (!error) return null;
  const ch = error.channelId?.trim() || "that channel";
  switch (error.code) {
    case "not_in_channel":
      return `Invite the bot to ${ch} so it can post replies.`;
    case "channel_not_found":
      return `The bot cannot access ${ch}. Check the channel ID or invite the bot.`;
    case "invalid_auth":
    case "token_revoked":
      return "A reply failed because Slack rejected the bot token.";
    case "rate_limited":
      return "Slack is rate limiting replies. Delivery will retry automatically.";
    case "timeout":
    case "network":
      return "A reply may not have reached Slack because the connection dropped.";
    case "ambiguous":
      return "A reply may not have reached Slack. GOAT did not send it again, so it is never posted twice.";
    default:
      return `Last reply to ${ch} failed (${error.code}).`;
  }
}

export function formatSlackPingFeedback(result: SlackPingResult): {
  readonly tone: "neutral" | "error";
  readonly text: string;
} {
  if (!result.ok) {
    return {
      tone: "error",
      text: result.message?.trim() || "Slack ping failed. Check your tokens and try reconnecting.",
    };
  }
  const base =
    result.latencyMs !== undefined
      ? `Connected in ${result.latencyMs} ms`
      : result.message?.trim() || "Slack ping succeeded";
  const parts = [
    base,
    result.teamName ? `workspace ${result.teamName}` : null,
    result.botUserId ? `bot ${result.botUserId}` : null,
    result.leaseSeq !== undefined && result.leaseSeq !== null ? `lease seq ${result.leaseSeq}` : null,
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
): string | null {
  const appToken = creds.appToken.trim();
  const botToken = creds.botToken.trim();
  if (appToken.length > 0 && !appToken.startsWith("xapp-")) {
    return "App-Level Token must start with xapp-.";
  }
  if (botToken.length > 0 && !botToken.startsWith("xoxb-")) {
    return "Bot User OAuth Token must start with xoxb-.";
  }
  if (draft.enabled && !((appToken.length > 0 || config?.hasAppToken) && (botToken.length > 0 || config?.hasBotToken))) {
    return "Add both an App-Level Token and a Bot Token before enabling Slack.";
  }
  if (draft.channelScope === "listed" && draft.allowedChannelIds.length === 0) {
    return "Add at least one allowed channel ID, or switch to all channels.";
  }
  for (const id of draft.allowedChannelIds) {
    if (!isValidSlackChannelId(id)) {
      return `Invalid channel ID in allowlist: ${id}.`;
    }
  }
  if (draft.botBindings.length > SLACK_BOT_BINDING_LIMIT) {
    return `Bot bindings cannot exceed ${SLACK_BOT_BINDING_LIMIT} entries.`;
  }
  const seen = new Set<string>();
  for (const binding of draft.botBindings) {
    if (!isValidSlackChannelId(binding.channelId)) {
      return `Invalid channel ID in bot bindings: ${binding.channelId}.`;
    }
    if (seen.has(binding.channelId)) {
      return `Duplicate bot binding for channel ${binding.channelId}.`;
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
  if (parts.length === 0) return { ok: false, error: "Enter a Slack channel ID such as C0123456789." };
  const invalid = parts.filter((p) => !isValidSlackChannelId(p));
  if (invalid.length > 0) {
    return { ok: false, error: `Use Slack channel IDs starting with C or G (invalid: ${invalid.join(", ")}).` };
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
    return { ok: false, error: `You can configure at most ${SLACK_BOT_BINDING_LIMIT} channel bot bindings.` };
  }
  const channelId = normalizeSlackChannelId(rawChannelId);
  const botId = (availableBots && availableBots.length > 0 ? rawBotId || availableBots[0]?.id || "" : rawBotId).trim();
  if (!isValidSlackChannelId(channelId)) {
    return { ok: false, error: "Enter a valid Slack channel ID such as C0123456789." };
  }
  if (botId.length === 0) {
    return { ok: false, error: "Choose or enter a bot ID to bind to this channel." };
  }
  if (existing.some((item) => item.channelId === channelId)) {
    return { ok: false, error: `Channel ${channelId} already has a bot binding.` };
  }
  return { ok: true, next: [...existing, { channelId, botId }] };
}
