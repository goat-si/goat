// Settings > Channels (Slack) on the phone: the method names, the phone_hello capability and the result shapes the
// phone and the session share. The session's goat2.slackChannel.* methods are in @goat2/client-runtime
// (goat2/slackChannelMethods.ts).
import type { SlackChannelResult } from "@goat2/contracts-rs";

export {
  DEFAULT_SLACK_APP_NAME,
  SLACK_APP_NAME_MAX_LENGTH,
  SLACK_MANIFEST_PRESETS,
  checkSlackTokenField,
  classifySlackToken,
  redactSlackSecrets,
  slackLinkCommand,
  slackManifestBundle,
  slackToolOptInScopes,
  swapSlackTokens,
} from "@goat2/contracts-rs";
export type {
  SlackChannelOp,
  SlackChannelResult,
  SlackConnectionConfig,
  SlackConnectionStatus,
  SlackLinkedUserView,
  SlackManifestBundle,
  SlackManifestPreset,
  SlackManifestToolOptIns,
  SlackToolOptIns,
  SlackTokenField,
  SlackTokenFieldCheck,
} from "@goat2/contracts-rs";

/** phone_hello capability a host adds once its phone socket serves slack_channel (Lane 3). */
export const GOAT2_PHONE_CAPABILITY_SLACK_CHANNEL = "slack_channel" as const;

export const GOAT2_SLACK_CHANNEL_METHODS = {
  availability: "goat2.slackChannel.availability",
  op: "goat2.slackChannel.op",
} as const;

/**
 * phone: the phone may read and change Slack here. desktop_only: the host runs Slack but serves its settings to its
 * own desktop app only. unsupported: this host has no Slack.
 */
export type Goat2SlackAvailability = "phone" | "desktop_only" | "unsupported";

export type Goat2SlackOpResult =
  | { readonly ok: true; readonly result: SlackChannelResult }
  | { readonly ok: false; readonly message: string; readonly reason: string };
