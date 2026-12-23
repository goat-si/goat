/**
 * Multi-platform bot channels (Slack, Discord, Telegram, and loopback sidecar slots): shared
 * method names, phone-safe op allowlist (mirrors crates/goat2-host-ws/src/ws/phone_policy.rs
 * bot_channel_policy), and secret redaction helpers. Pure @goat2/contracts-rs only
 * (goat2-client-impure-imports).
 */
import {
  redactSlackSecrets,
  slackLinkCommand,
  type BotChannelOp,
  type BotChannelResult as ContractBotChannelResult,
  type ChannelConnectionConfig as ContractChannelConnectionConfig,
  type ChannelPlatform as ContractChannelPlatform,
} from "@goat2/contracts-rs";

export { redactSlackSecrets, slackLinkCommand };
export type {
  BotChannelOp,
  ChannelAttachmentCapability,
  ChannelAuthMode,
  ChannelBotBinding,
  ChannelConnectionMode,
  ChannelConnectionStatus,
  ChannelLinkCodeView,
  ChannelLinkedUserView,
  ChannelOAuthStartResult,
  ChannelPingView,
  ChannelScope,
  ChannelScopeOption,
  SidecarBackpressurePolicy,
  SidecarDeliveryFailureReason,
  SidecarDeliveryReceipt,
  SidecarDeliveryReceiptState,
  SidecarSlotInput,
  SidecarSlotSettings,
  SidecarSlotState,
  SidecarSlotSummary,
  SidecarSlotView,
} from "@goat2/contracts-rs";

/** Every platform a `bot_channel` op can name, loopback sidecar slots included. */
export type BotChannelPlatform = ContractChannelPlatform;

/**
 * Messenger platforms that own connections (Slack, Discord, Telegram). A sidecar slot owns no
 * connection: it is listed and managed with the `*_sidecar_slot` ops, never as a connection.
 */
export type ChannelPlatform = Exclude<ContractChannelPlatform, "sidecar">;

/** A messenger connection (never a sidecar slot). */
export type ChannelConnectionConfig = Omit<ContractChannelConnectionConfig, "platform"> & {
  readonly platform: ChannelPlatform;
};

type MessengerConnectionField<T> = T extends ContractChannelConnectionConfig
  ? ChannelConnectionConfig
  : T extends ReadonlyArray<infer U>
    ? Array<MessengerConnectionField<U>>
    : T;

/** `BotChannelResult` whose connections are messenger connections (see {@link ChannelPlatform}). */
export type BotChannelResult = ContractBotChannelResult extends infer R
  ? R extends unknown
    ? { [K in keyof R]: MessengerConnectionField<R[K]> }
    : never
  : never;

export function isMessengerChannelPlatform(platform: BotChannelPlatform): platform is ChannelPlatform {
  return platform !== "sidecar";
}

function isMessengerConnection(c: ContractChannelConnectionConfig): c is ChannelConnectionConfig {
  return isMessengerChannelPlatform(c.platform);
}

/**
 * Narrows a host answer to messenger connections. A host never reports a sidecar slot as a
 * connection; one that did is dropped (lists) or refused (single connection answers).
 */
export function toMessengerBotChannelResult(result: ContractBotChannelResult): BotChannelResult | null {
  switch (result.kind) {
    case "connections":
      return { ...result, connections: result.connections.filter(isMessengerConnection) };
    case "connection":
      return isMessengerConnection(result.connection) ? { ...result, connection: result.connection } : null;
    case "ping": {
      const { connection, ...rest } = result;
      if (connection === undefined) return rest;
      return isMessengerConnection(connection) ? { ...rest, connection } : rest;
    }
    case "oauth_start":
    case "link_code":
    case "scopes":
    case "removed":
    case "sidecar_slots":
    case "sidecar_slot":
      return result;
  }
}

export type Goat2BotChannelsAvailability = "available" | "disabled" | "unsupported";

export type Goat2BotChannelOpResult =
  | { readonly ok: true; readonly result: BotChannelResult }
  | { readonly ok: false; readonly message: string; readonly reason: string };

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
