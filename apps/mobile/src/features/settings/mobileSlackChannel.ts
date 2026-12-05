// Settings › Channels (Slack) on the phone: what the screen shows for the GOAT Bot's computer, read from the
// goat2.slackChannel.* session methods (client-runtime goat2/slackChannelMethods.ts). Hosts serve Slack settings to a
// paired phone only with the slack_channel phone capability; before that the screen says Slack is set up from the
// desktop app and offers the manifest tools, which work without the computer.
import { redactSlackSecrets } from "@goat/client-runtime/goat2/slack-channel";
import type {
  Goat2SlackAvailability,
  SlackChannelOp,
  SlackChannelResult,
  SlackConnectionConfig,
  SlackConnectionStatus,
  SlackLinkedUserView,
} from "@goat/client-runtime/goat2/slack-channel";

export type MobileSlackState =
  | { readonly kind: "no_computer" }
  | { readonly kind: "offline"; readonly computer: string }
  | { readonly kind: "checking"; readonly computer: string }
  | { readonly kind: "unsupported"; readonly computer: string }
  | { readonly kind: "desktop_only"; readonly computer: string }
  | { readonly kind: "error"; readonly computer: string; readonly message: string }
  | {
      readonly kind: "ready";
      readonly computer: string;
      readonly config: SlackConnectionConfig | null;
      readonly linkedUsers: ReadonlyArray<SlackLinkedUserView>;
    };

/** What the session's availability answer means here; a session without the method is an older server. */
export function mobileSlackAvailabilityState(
  computer: string,
  availability: Goat2SlackAvailability | null,
  serverHasSlack: boolean,
): MobileSlackState | "read_settings" {
  if (availability === "phone") return "read_settings";
  if (availability === "desktop_only" || (availability === null && serverHasSlack)) {
    return { kind: "desktop_only", computer };
  }
  return { kind: "unsupported", computer };
}

export function mobileSlackReadyState(computer: string, result: SlackChannelResult): MobileSlackState {
  return { kind: "ready", computer, config: result.config ?? null, linkedUsers: result.linkedUsers };
}

/** Setup is unfinished until both tokens are stored. */
export function mobileSlackNeedsSetup(config: SlackConnectionConfig | null): boolean {
  return config === null || !config.hasAppToken || !config.hasBotToken;
}

const STATUS_TEXT: Readonly<Record<SlackConnectionStatus, string>> = {
  disabled: "Off",
  connecting: "Connecting",
  connected: "Connected",
  reconnecting: "Reconnecting",
  error: "Error",
};

/** Home's Channels row and the screen's first line. */
export function mobileSlackStatusText(state: MobileSlackState | null): string {
  if (state === null) return "Checking...";
  switch (state.kind) {
    case "no_computer":
      return "No computer paired";
    case "offline":
      return "Computer offline";
    case "checking":
      return "Checking...";
    case "unsupported":
      return "Not available on this computer";
    case "desktop_only":
      return "Set up in the desktop app";
    case "error":
      return "Couldn't read Slack settings";
    case "ready":
      return mobileSlackNeedsSetup(state.config) ? "Not set up" : STATUS_TEXT[state.config?.status ?? "disabled"];
  }
}

const CONNECTION_ERRORS: Readonly<Record<string, string>> = {
  token_revoked: "Slack revoked the token. Paste a new one.",
  app_uninstalled: "The Slack app was uninstalled from the workspace.",
  invalid_token: "Slack rejected the token.",
  missing_token: "A token is missing.",
  owner_missing: "The computer has no owner account for Slack.",
  workspace_mismatch: "The tokens belong to different workspaces.",
  lease_conflict: "Another computer holds the Slack connection.",
};
const RAW_TOKEN = /\b(?:xapp|xoxb|xoxp|xoxe|xoxa)-/i;

/** The host's redacted error in words; anything token-shaped is never shown. */
export function mobileSlackErrorText(lastError: string | null | undefined): string | null {
  const trimmed = lastError?.trim();
  if (!trimmed) return null;
  if (CONNECTION_ERRORS[trimmed]) return CONNECTION_ERRORS[trimmed];
  return RAW_TOKEN.test(trimmed) ? "Slack rejected the credentials." : redactSlackSecrets(trimmed);
}

/**
 * Step 2's Connect from the phone: both tokens, Slack on, and the connection's policy as it is (a new one starts
 * with linked accounts only and approval-required for everyone else, as on the desktop).
 */
export function mobileSlackConfigureOp(
  config: SlackConnectionConfig | null,
  tokens: { readonly appToken: string; readonly botToken: string },
): SlackChannelOp {
  const appToken = tokens.appToken.trim();
  const botToken = tokens.botToken.trim();
  return {
    op: "configure",
    ...(config ? { connectionId: config.connectionId } : {}),
    enabled: true,
    authMode: config?.authMode ?? "linked",
    unlinkedRuntimeModeCeiling: config?.unlinkedRuntimeModeCeiling ?? "approval-required",
    channelScope: config?.channelScope ?? "all",
    allowedChannelIds: [...(config?.allowedChannelIds ?? [])],
    botBindings: (config?.botBindings ?? []).map((binding) => ({ ...binding })),
    credentials: {
      ...(appToken ? { appToken } : {}),
      ...(botToken ? { botToken } : {}),
      clearCredentials: false,
    },
  };
}

/** Why Connect cannot go yet, in words; null when it can. Names token kinds, never values. */
export function mobileSlackTokensProblem(
  config: SlackConnectionConfig | null,
  tokens: { readonly appToken: string; readonly botToken: string },
): string | null {
  const app = tokens.appToken.trim();
  const bot = tokens.botToken.trim();
  if ((app.length === 0 && config?.hasAppToken !== true) || (bot.length === 0 && config?.hasBotToken !== true)) {
    return "Add both the Bot Token (xoxb-) and the App-Level Token (xapp-).";
  }
  if (bot.length > 0 && !bot.startsWith("xoxb-")) return "The Bot Token starts with xoxb-.";
  if (app.length > 0 && !app.startsWith("xapp-")) return "The App-Level Token starts with xapp-.";
  return null;
}

