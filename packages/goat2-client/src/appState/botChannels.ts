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
  type ChannelConnectionMode,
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
 * Destructive disconnect and remove_connection, and the sidecar upsert (it carries the bearer
 * token), stop-and-restart (it sends `POST /shutdown`) and removal remain LocalUiOnly on desktop.
 */
export type MobileBotChannelPhoneOp = Exclude<
  BotChannelOp,
  | { readonly op: "disconnect" }
  | { readonly op: "remove_connection" }
  | { readonly op: "upsert_sidecar_slot" }
  | { readonly op: "stop_and_restart_sidecar_slot" }
  | { readonly op: "remove_sidecar_slot" }
>;

/**
 * Exhaustive mirror of bot_channel_policy: `true` = allowed with a phone scope, `false` =
 * LocalUiOnly. A new op does not compile until it is decided here (and in phone_policy.rs).
 */
export const BOT_CHANNEL_PHONE_POLICY: { readonly [K in BotChannelOp["op"]]: K extends MobileBotChannelPhoneOp["op"] ? true : false } = {
  list_connections: true,
  get_connection: true,
  list_scopes: true,
  start_oauth: true,
  complete_oauth: true,
  configure_byob: true,
  test_ping: true,
  reconnect: true,
  issue_link_code: true,
  unlink_user: true,
  update_routing: true,
  disconnect: false,
  remove_connection: false,
  list_sidecar_slots: true,
  reconnect_sidecar_slot: true,
  upsert_sidecar_slot: false,
  stop_and_restart_sidecar_slot: false,
  remove_sidecar_slot: false,
};

const PHONE_BOT_CHANNEL_OPS: ReadonlySet<BotChannelOp["op"]> = new Set(
  (Object.keys(BOT_CHANNEL_PHONE_POLICY) as Array<BotChannelOp["op"]>).filter(
    (op) => BOT_CHANNEL_PHONE_POLICY[op],
  ),
);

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
