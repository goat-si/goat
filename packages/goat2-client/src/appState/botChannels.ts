/**
 * Multi-platform bot channels (Slack, Discord, Telegram) on the phone: shared method names,
 * phone-safe op allowlist (mirrors crates/goat2-host-ws/src/ws/phone_policy.rs bot_channel_policy),
 * and secret redaction helpers. Pure @goat2/contracts-rs only (goat2-client-impure-imports).
 */
import {
  redactSlackSecrets,
  slackLinkCommand,
  type BotChannelOp,
  type BotChannelResult,
  type ChannelConnectionMode,
  type ChannelPlatform,
} from "@goat2/contracts-rs";

export { redactSlackSecrets, slackLinkCommand };
export type {
  BotChannelOp,
  BotChannelResult,
  ChannelAttachmentCapability,
  ChannelAuthMode,
  ChannelBotBinding,
  ChannelConnectionConfig,
  ChannelConnectionMode,
  ChannelConnectionStatus,
  ChannelLinkCodeView,
  ChannelLinkedUserView,
  ChannelOAuthStartResult,
  ChannelPingView,
  ChannelPlatform,
  ChannelScope,
  ChannelScopeOption,
} from "@goat2/contracts-rs";

export const GOAT2_BOT_CHANNEL_METHODS = {
  availability: "goat2.botChannel.availability",
  op: "goat2.botChannel.op",
} as const;

export type Goat2BotChannelsAvailability = "available" | "disabled" | "unsupported";

export type Goat2BotChannelOpResult =
  | { readonly ok: true; readonly result: BotChannelResult }
  | { readonly ok: false; readonly message: string; readonly reason: string };

/**
 * Operations permitted over a paired phone socket (phone_policy.rs bot_channel_policy).
 * Destructive disconnect and remove_connection remain LocalUiOnly on desktop.
 */
export type MobileBotChannelPhoneOp = Exclude<
  BotChannelOp,
  | { readonly op: "disconnect" }
  | { readonly op: "remove_connection" }
>;

const PHONE_BOT_CHANNEL_OPS: ReadonlySet<BotChannelOp["op"]> = new Set<MobileBotChannelPhoneOp["op"]>([
  "list_connections",
  "get_connection",
  "list_scopes",
  "start_oauth",
  "complete_oauth",
  "configure_byob",
  "test_ping",
  "reconnect",
  "issue_link_code",
  "unlink_user",
  "update_routing",
]);

export function isMobileBotChannelPhoneOp(op: BotChannelOp): op is MobileBotChannelPhoneOp {
  return PHONE_BOT_CHANNEL_OPS.has(op.op);
}

const DISCORD_TOKEN_RE = /\b[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{20,}\b/g;
const TELEGRAM_TOKEN_RE = /\b\d{6,12}:[A-Za-z0-9_-]{25,}\b/g;
const HANDOFF_KV_RE = /(handoff_?code|handoff|bot_?token|app_?token|signing_?secret|public_?key)=([^\s&"']+)/gi;

/** Redacts Slack, Discord, Telegram, and OAuth handoff secrets before displaying any host/bridge error. */
export function redactBotChannelSecrets(raw: string): string {
  return redactSlackSecrets(raw)
    .replace(DISCORD_TOKEN_RE, "[redacted]")
    .replace(TELEGRAM_TOKEN_RE, "[redacted]")
    .replace(HANDOFF_KV_RE, "$1=[redacted]");
}

/** Formats the one-time user link command for Slack/Discord/Telegram. */
export function botChannelLinkCommand(
  code: string,
  platform?: ChannelPlatform,
  mode?: ChannelConnectionMode,
): string {
  const clean = code.trim();
  if (platform === "telegram") {
    return `/start ${clean}`;
  }
  if (platform === "discord" && mode === "oauthManaged") {
    return `/link ${clean}`;
  }
  return slackLinkCommand(code);
}
