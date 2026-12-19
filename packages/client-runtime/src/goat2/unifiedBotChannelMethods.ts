// Settings > Channels (Slack, Discord, Telegram) on the phone: routes the unified `bot_channel`
// command when `host_status.botChannels` is true. Tokens/BYOB config, disconnect, and removal stay
// LocalUiOnly on desktop (phone_policy.rs bot_channel_policy); OAuth handoff and link/ping/reconnect
// run over the paired E2EE Pen 2 session.
import {
  GOAT2_BOT_CHANNEL_METHODS,
  isMobileBotChannelPhoneOp,
  redactBotChannelSecrets,
  toMessengerBotChannelResult,
  type BotChannelOp,
  type Goat2BotChannelOpResult,
  type Goat2BotChannelsAvailability,
} from "@goat2/client/bot-channels";
import * as Effect from "effect/Effect";
import {
  GOAT2_BOT_API_METHODS,
  isMobileBotApiPhoneOp,
  redactBotApiSecrets,
  type BotApiOp,
  type Goat2BotApiOpResult,
} from "@goat2/client";
import type { Goat2Wire } from "./threadRegistry.ts";

const DISABLED: Goat2BotChannelOpResult = {
  ok: false,
  reason: "bot_channels_disabled",
  message: "Multi-platform bot channels are disabled on this computer.",
};

const LOCAL_UI_ONLY: Goat2BotChannelOpResult = {
  ok: false,
  reason: "local_ui_only",
  message: "Disconnect and Remove stay in the GOAT desktop app: Settings › Channels.",
};

const UNKNOWN: Goat2BotChannelOpResult = {
  ok: false,
  reason: "unknown",
  message: "The connection dropped before the computer answered. Check the status before trying again.",
};

const hostServesBotChannels = (wire: Goat2Wire): boolean | null =>
  (wire as { botChannels?: () => boolean | null }).botChannels?.() ?? null;

export function goat2BotChannelsAvailability(
  wire: Goat2Wire,
): Effect.Effect<Goat2BotChannelsAvailability> {
  return Effect.gen(function* () {
    let supported = hostServesBotChannels(wire);
    if (supported === null) {
      yield* wire.probe.pipe(Effect.ignore);
      supported = hostServesBotChannels(wire);
    }
    return supported === true ? ("available" as const) : ("disabled" as const);
  }).pipe(Effect.catch(() => Effect.succeed<Goat2BotChannelsAvailability>("unsupported")));
}

/** Runs one phone-safe `bot_channel` op when `host_status.botChannels` is enabled. */
export function runGoat2BotChannelOp(
  wire: Goat2Wire,
  op: BotChannelOp,
): Effect.Effect<Goat2BotChannelOpResult> {
  return Effect.gen(function* () {
    if (!isMobileBotChannelPhoneOp(op)) return LOCAL_UI_ONLY;
    const availability = yield* goat2BotChannelsAvailability(wire);
    if (availability !== "available") return DISABLED;
    const value = yield* wire.command({ type: "bot_channel", request: op });
    const result = value?.botChannel;
    const narrowed = result === undefined || result === null ? null : toMessengerBotChannelResult(result);
    if (narrowed === null) {
      return {
        ok: false,
        reason: "no_answer",
        message: "The computer did not return channel settings.",
      } satisfies Goat2BotChannelOpResult;
    }
    return { ok: true, result: narrowed } satisfies Goat2BotChannelOpResult;
  }).pipe(
    Effect.catch((error: unknown): Effect.Effect<Goat2BotChannelOpResult> => {
      const e = error as { _tag?: unknown; reason?: unknown; message?: unknown };
      if (e?._tag === "Goat2ResultUnknownError") return Effect.succeed(UNKNOWN);
      return Effect.succeed({
        ok: false,
        reason: typeof e?.reason === "string" ? e.reason : "failed",
        message:
          typeof e?.message === "string" && e.message.trim()
            ? redactBotChannelSecrets(e.message)
            : "The computer did not take this.",
      });
    }),
  );
}

export const registerGoat2UnifiedBotChannelMethods = () => ({
  [GOAT2_BOT_CHANNEL_METHODS.availability]: (wire: Goat2Wire) =>
    goat2BotChannelsAvailability(wire),
  [GOAT2_BOT_CHANNEL_METHODS.op]: (wire: Goat2Wire, input: unknown) =>
    runGoat2BotChannelOp(wire, input as BotChannelOp),
});

const BOT_API_LOCAL_UI_ONLY: Goat2BotApiOpResult = {
  ok: false,
  reason: "local_ui_only",
  message: "Bot API keys and owner access can only be changed in the GOAT desktop app.",
};

const BOT_API_UNKNOWN: Goat2BotApiOpResult = {
  ok: false,
  reason: "unknown",
  message: "The connection dropped before the computer answered. Check the API status before trying again.",
};

/** Runs a phone-safe `bot_api` read. Key issuance and permission changes never cross the phone socket. */
export function runGoat2BotApiOp(
  wire: Goat2Wire,
  op: BotApiOp,
): Effect.Effect<Goat2BotApiOpResult> {
  return Effect.gen(function* () {
    if (!isMobileBotApiPhoneOp(op)) return BOT_API_LOCAL_UI_ONLY;
    const value = yield* wire.command({ type: "bot_api", request: op });
    const result = value?.botApi;
    if (result === undefined || result === null) {
      return {
        ok: false,
        reason: "no_answer",
        message: "The computer did not return bot API settings.",
      } satisfies Goat2BotApiOpResult;
    }
    return { ok: true, result } satisfies Goat2BotApiOpResult;
  }).pipe(
    Effect.catch((error: unknown): Effect.Effect<Goat2BotApiOpResult> => {
      const e = error as { _tag?: unknown; reason?: unknown; message?: unknown };
      if (e?._tag === "Goat2ResultUnknownError") return Effect.succeed(BOT_API_UNKNOWN);
      return Effect.succeed({
        ok: false,
        reason: typeof e?.reason === "string" ? e.reason : "failed",
        message:
          typeof e?.message === "string" && e.message.trim()
            ? redactBotApiSecrets(e.message)
            : "The computer did not answer the bot API request.",
      });
    }),
  );
}

export const registerGoat2UnifiedBotApiMethods = () => ({
  [GOAT2_BOT_API_METHODS.op]: (wire: Goat2Wire, input: unknown) =>
    runGoat2BotApiOp(wire, input as BotApiOp),
});
