// Pure state, OAuth callback verification, and localized presentation helpers for GOAT 2
// unified multi-platform bot channels (Slack, Discord, Telegram) on mobile.
import {
  botChannelLinkCommand,
  redactBotChannelSecrets,
  type ChannelConnectionConfig,
  type ChannelConnectionMode,
  type ChannelConnectionStatus,
  type ChannelLinkedUserView,
  type ChannelPlatform,
} from "@goat2/client/bot-channels";

import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";
import { constantTimeEqual, parseMobileOAuthCallback } from "../cloud/mobileOAuth";

export const BOT_CHANNEL_PLATFORMS: ReadonlyArray<ChannelPlatform> = [
  "slack",
  "discord",
  "telegram",
];

export const BOT_CHANNEL_MOBILE_CALLBACK_URI = "goat2://oauth/callback";
export const TELEGRAM_OFFICIAL_BOT_HANDLE = "trygoat_ai_bot";

export type MobileBotChannelsState =
  | { readonly kind: "no_computer" }
  | { readonly kind: "offline"; readonly computer: string }
  | { readonly kind: "checking"; readonly computer: string }
  | { readonly kind: "legacy_slack"; readonly computer: string }
  | { readonly kind: "error"; readonly computer: string; readonly message: string }
  | {
      readonly kind: "ready";
      readonly computer: string;
      readonly connections: ReadonlyArray<ChannelConnectionConfig>;
      readonly linkedUsersByConnection: Readonly<
        Record<string, ReadonlyArray<ChannelLinkedUserView>>
      >;
    };

export type ParsedBotChannelOAuthCallback =
  | { readonly ok: true; readonly state: string; readonly handoffCode: string }
  | { readonly ok: false; readonly error: string };

/**
 * Parses the custom-scheme callback URL returned by ASWebAuthenticationSession / Custom Tabs.
 * Accepts both the canonical `code`/`handoff_code` + `state` format (via `parseMobileOAuthCallback`)
 * and the channels-bridge `handoff` + `state_ref` redirect format.
 */
export function parseBotChannelOAuthCallback(
  callbackUrl: string,
  expectedRedirectUri: string,
  expectedState: string,
  gt: SafeGTFn = fallbackTranslate,
): ParsedBotChannelOAuthCallback {
  let parsed: URL;
  let expected: URL;
  try {
    parsed = new URL(callbackUrl);
    expected = new URL(expectedRedirectUri);
  } catch {
    return { ok: false, error: gt("Malformed OAuth callback URL.") };
  }

  if (
    parsed.protocol.toLowerCase() !== expected.protocol.toLowerCase() ||
    parsed.hostname.toLowerCase() !== expected.hostname.toLowerCase() ||
    parsed.pathname !== expected.pathname ||
    parsed.username ||
    parsed.password ||
    parsed.port ||
    parsed.hash
  ) {
    return {
      ok: false,
      error: gt("OAuth callback did not match the allowlisted app redirect URI."),
    };
  }

  const errParam = parsed.searchParams.get("error");
  if (errParam) {
    return {
      ok: false,
      error: redactBotChannelSecrets(errParam) || gt("Sign-in was declined."),
    };
  }

  if (
    parsed.searchParams.has("state") &&
    (parsed.searchParams.has("code") || parsed.searchParams.has("handoff_code"))
  ) {
    const standard = parseMobileOAuthCallback(callbackUrl, expectedRedirectUri, expectedState);
    return standard.ok
      ? { ok: true, state: standard.state, handoffCode: standard.code }
      : { ok: false, error: standard.error };
  }

  const handoff = (
    parsed.searchParams.get("handoff") ??
    parsed.searchParams.get("handoff_code") ??
    parsed.searchParams.get("code") ??
    ""
  ).trim();
  if (!handoff) {
    return { ok: false, error: gt("OAuth callback did not include a handoff code.") };
  }

  const returnedState = parsed.searchParams.get("state") ?? "";
  if (returnedState) {
    if (!constantTimeEqual(returnedState, expectedState)) {
      return { ok: false, error: gt("OAuth state mismatch. Please try connecting again.") };
    }
    return { ok: true, state: returnedState, handoffCode: handoff };
  }

  const stateRef = (parsed.searchParams.get("state_ref") ?? "").trim();
  if (!stateRef || expectedState.length < 16) {
    return { ok: false, error: gt("OAuth state reference missing. Please try connecting again.") };
  }
  return { ok: true, state: expectedState, handoffCode: handoff };
}

/** Validates that a Telegram deep-link URL uses an expected Telegram origin or scheme. */
export function isBotChannelDeepLinkSafeUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl);
    const protocol = parsed.protocol.toLowerCase();
    const host = parsed.hostname.toLowerCase();
    if (protocol === "tg:") return true;
    if (protocol === "https:") {
      return host === "t.me" || host === "telegram.me";
    }
    return false;
  } catch {
    return false;
  }
}

export function connectionsForPlatform(
  connections: ReadonlyArray<ChannelConnectionConfig>,
  platform: ChannelPlatform,
): ReadonlyArray<ChannelConnectionConfig> {
  return connections.filter((conn) => conn.platform === platform);
}

export function isBotChannelConnectionActive(config: ChannelConnectionConfig): boolean {
  return config.enabled && config.status !== "disabled";
}

export function connectedChannelsCount(
  connections: ReadonlyArray<ChannelConnectionConfig>,
): number {
  return connections.filter((conn) => conn.status === "connected").length;
}

export function botChannelPlatformLabel(platform: ChannelPlatform, gt: SafeGTFn): string {
  switch (platform) {
    case "slack":
      return gt("Slack");
    case "discord":
      return gt("Discord");
    case "telegram":
      return gt("Telegram");
  }
}

export function botChannelModeLabel(mode: ChannelConnectionMode, gt: SafeGTFn): string {
  return mode === "oauthManaged" ? gt("1-Click OAuth") : gt("BYOB");
}

export function botChannelStatusLabel(status: ChannelConnectionStatus, gt: SafeGTFn): string {
  switch (status) {
    case "disabled":
      return gt("Off");
    case "connecting":
      return gt("Connecting");
    case "connected":
      return gt("Connected");
    case "reconnecting":
      return gt("Reconnecting");
    case "error":
      return gt("Error");
  }
}

export function botChannelAccessLabel(config: ChannelConnectionConfig, gt: SafeGTFn): string {
  if (config.authMode !== "workspace") {
    return gt("Linked accounts only", { $context: "channelAccess" });
  }
  const mode =
    config.unlinkedRuntimeModeCeiling === "full-access"
      ? gt("Full Access", { $context: "channelAccess" })
      : config.unlinkedRuntimeModeCeiling === "auto"
        ? gt("Auto", { $context: "channelAccess" })
        : config.unlinkedRuntimeModeCeiling === "auto-accept-edits"
          ? gt("Auto-accept edits", { $context: "channelAccess" })
          : config.unlinkedRuntimeModeCeiling === "approval-required"
            ? gt("Approval required", { $context: "channelAccess" })
            : gt("Custom", { $context: "channelAccess" });
  return gt("Everyone in the workspace: {mode}", { $context: "channelAccess", mode });
}

export function botChannelAttachmentNote(config: ChannelConnectionConfig, gt: SafeGTFn): string {
  const hostNote = config.attachmentCapability.note?.trim();
  if (hostNote) return redactBotChannelSecrets(hostNote);
  if (config.attachmentCapability.inboundDirect && config.attachmentCapability.outboundDirect) {
    return gt("Direct inbound and outbound file transfers enabled (0 B bridge egress).");
  }
  if (config.attachmentCapability.inboundDirect || config.attachmentCapability.outboundDirect) {
    return gt("Partial direct file transfers enabled; check desktop settings for details.");
  }
  if (config.mode === "oauthManaged") {
    return gt("1-Click OAuth keeps 0 B bridge egress: direct file transfers require desktop BYOB mode.");
  }
  return gt("Direct file transfers are off for this connection.");
}

const KNOWN_CHANNEL_ERRORS: Readonly<Record<string, string>> = {
  token_revoked: "Credentials were revoked. Reconnect or update tokens on desktop.",
  app_uninstalled: "The bot app was removed from the workspace or server.",
  invalid_token: "The platform rejected the credentials.",
  missing_token: "Credentials are missing for this connection.",
  owner_missing: "This computer has no owner account linked for channel OAuth.",
  workspace_mismatch: "Tokens belong to different workspaces.",
  lease_conflict: "Another computer currently holds this channel connection.",
};

export function botChannelErrorText(
  lastError: string | null | undefined,
  gt: SafeGTFn,
): string | null {
  const trimmed = lastError?.trim();
  if (!trimmed) return null;
  if (trimmed === "token_revoked") return gt("Credentials were revoked. Reconnect or update tokens on desktop.");
  if (trimmed === "app_uninstalled") return gt("The bot app was removed from the workspace or server.");
  if (trimmed === "invalid_token") return gt("The platform rejected the credentials.");
  if (trimmed === "missing_token") return gt("Credentials are missing for this connection.");
  if (trimmed === "owner_missing") return gt("This computer has no owner account linked for channel OAuth.");
  if (trimmed === "workspace_mismatch") return gt("Tokens belong to different workspaces.");
  if (trimmed === "lease_conflict") return gt("Another computer currently holds this channel connection.");
  if (KNOWN_CHANNEL_ERRORS[trimmed]) return KNOWN_CHANNEL_ERRORS[trimmed];
  return redactBotChannelSecrets(trimmed);
}

export function botChannelConnectionTitle(
  config: ChannelConnectionConfig,
  gt: SafeGTFn,
): string {
  return (
    config.displayName?.trim() ||
    config.botHandle?.trim() ||
    config.externalScopeId?.trim() ||
    botChannelPlatformLabel(config.platform, gt)
  );
}

export function botChannelConnectCtaLabel(
  platform: ChannelPlatform,
  existingCount: number,
  gt: SafeGTFn,
): string {
  switch (platform) {
    case "slack":
      return existingCount > 0 ? gt("Add Slack Workspace") : gt("Connect Slack Workspace");
    case "discord":
      return existingCount > 0 ? gt("Add Discord Server") : gt("Connect Discord");
    case "telegram":
      return existingCount > 0 ? gt("Link Another Telegram Chat") : gt("Connect Telegram");
  }
}

export function botChannelsRowStatusText(
  state: MobileBotChannelsState | null,
  gt: SafeGTFn,
): string {
  if (state === null) return gt("Checking...");
  switch (state.kind) {
    case "no_computer":
      return gt("No computer paired");
    case "offline":
      return gt("Computer offline");
    case "checking":
      return gt("Checking...");
    case "legacy_slack":
      return gt("Set up in the desktop app");
    case "error":
      return gt("Couldn't read channel settings");
    case "ready": {
      if (state.connections.length === 0) {
        return gt("Connect Slack, Discord, or Telegram");
      }
      const active = connectedChannelsCount(state.connections);
      if (active === 0) {
        return state.connections.length === 1
          ? gt("1 channel configured")
          : gt("{count} channels configured", { count: state.connections.length });
      }
      return active === 1
        ? gt("1 connected")
        : gt("{count} connected", { count: active });
    }
  }
}

export { botChannelLinkCommand };
