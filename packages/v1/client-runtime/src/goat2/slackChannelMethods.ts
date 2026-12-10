// Settings > Channels (Slack) on the phone: the GOAT 2 host's slack_channel command (get_settings, test_ping, reconnect,
// disconnect, issue_link_code, unlink_user, configure) as goat2.slackChannel.* session methods, read the way
// goat2.phoneCapabilities is. Hosts answer slack_channel on a paired phone only when phone_hello advertises the
// slack_channel capability; until then (every host before Lane 3) the phone sends nothing and says Slack is set up from
// the desktop app. host_status.slackChannel tells that apart from a host that has no Slack at all. The method names,
// the capability and the result shapes are @goat2/client/slack-channel.
import { redactSlackSecrets, type SlackChannelOp } from "@goat2/contracts-rs";
import {
  GOAT2_PHONE_CAPABILITY_SLACK_CHANNEL,
  GOAT2_SLACK_CHANNEL_METHODS,
  type Goat2SlackAvailability,
  type Goat2SlackOpResult,
} from "@goat2/client/slack-channel";
import * as Effect from "effect/Effect";
import type { Goat2Wire } from "./threadRegistry.ts";

const DESKTOP_ONLY: Goat2SlackOpResult = {
  ok: false,
  reason: "desktop_only",
  message: "This computer manages Slack from its desktop app. Update GOAT on it to manage Slack from your phone.",
};
const UNKNOWN: Goat2SlackOpResult = {
  ok: false,
  reason: "unknown",
  message: "The connection dropped before the computer answered. Check the status before trying again.",
};

const phoneServesSlack = (wire: Goat2Wire) =>
  wire.hello.pipe(Effect.map((hello) => hello.hello.capabilities.includes(GOAT2_PHONE_CAPABILITY_SLACK_CHANNEL)));

const hostRunsSlack = (wire: Goat2Wire) => (wire as { slackChannel?: () => boolean | null }).slackChannel?.() ?? null;

export function goat2SlackAvailability(wire: Goat2Wire): Effect.Effect<Goat2SlackAvailability> {
  return Effect.gen(function* () {
    if (yield* phoneServesSlack(wire)) return "phone" as const;
    let runs = hostRunsSlack(wire);
    if (runs === null) {
      yield* wire.probe.pipe(Effect.ignore);
      runs = hostRunsSlack(wire);
    }
    return runs === true ? ("desktop_only" as const) : ("unsupported" as const);
  }).pipe(Effect.catch(() => Effect.succeed<Goat2SlackAvailability>("unsupported")));
}

/** One slack_channel op, only to a host whose phone socket serves it; tokens go out on configure and never come back. */
export function runGoat2SlackOp(wire: Goat2Wire, op: SlackChannelOp): Effect.Effect<Goat2SlackOpResult> {
  return Effect.gen(function* () {
    if (!(yield* phoneServesSlack(wire))) return DESKTOP_ONLY;
    const value = yield* wire.command({ type: "slack_channel", request: op });
    const result = value?.slackChannel;
    if (result === undefined || result === null) {
      return { ok: false, reason: "no_answer", message: "The computer did not return Slack settings." } satisfies Goat2SlackOpResult;
    }
    return { ok: true, result } satisfies Goat2SlackOpResult;
  }).pipe(
    Effect.catch((error: unknown): Effect.Effect<Goat2SlackOpResult> => {
      const e = error as { _tag?: unknown; reason?: unknown; message?: unknown };
      if (e?._tag === "Goat2ResultUnknownError") return Effect.succeed(UNKNOWN);
      return Effect.succeed({
        ok: false,
        reason: typeof e?.reason === "string" ? e.reason : "failed",
        message: typeof e?.message === "string" && e.message.trim() ? redactSlackSecrets(e.message) : "The computer did not take this.",
      });
    }),
  );
}

export const registerGoat2SlackChannelMethods = () => ({
  [GOAT2_SLACK_CHANNEL_METHODS.availability]: (wire: Goat2Wire) => goat2SlackAvailability(wire),
  [GOAT2_SLACK_CHANNEL_METHODS.op]: (wire: Goat2Wire, input: unknown) => runGoat2SlackOp(wire, input as SlackChannelOp),
});

