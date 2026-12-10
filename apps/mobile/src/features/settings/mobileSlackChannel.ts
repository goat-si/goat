// Settings › Channels (Slack) on the phone: what the screen shows for the GOAT Bot's computer, read from the
// goat2.slackChannel.* session methods (client-runtime goat2/slackChannelMethods.ts). Hosts serve Slack settings to a
// paired phone only with the slack_channel phone capability, and then only the ops that carry no token
// (crates/goat2-host-ws/src/ws/phone.rs slack_channel_policy): tokens and Disconnect stay in the desktop app.
import { redactSlackSecrets } from "@goat2/client/slack-channel";
import type {
  Goat2SlackAvailability,
  SlackChannelOp,
  SlackChannelResult,
  SlackConnectionConfig,
  SlackConnectionStatus,
  SlackLinkedUserView,
} from "@goat2/client/slack-channel";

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

/**
 * The ops a paired phone may send. phone.rs keeps `configure` (it carries tokens) and `disconnect` on the desktop
 * app (LocalUiOnly); the phone socket refuses them, so the phone never offers them.
 */
export type MobileSlackPhoneOp = Exclude<SlackChannelOp, { readonly op: "configure" } | { readonly op: "disconnect" }>;

const PHONE_OPS: ReadonlySet<SlackChannelOp["op"]> = new Set<MobileSlackPhoneOp["op"]>([
  "get_settings",
  "list_channels",
  "test_ping",
  "reconnect",
  "issue_link_code",
  "unlink_user",
  "set_tool_opt_ins",
]);

export function isMobileSlackPhoneOp(op: SlackChannelOp): op is MobileSlackPhoneOp {
  return PHONE_OPS.has(op.op);
}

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

export type MobileSlackAccessMode = "full-access" | "auto" | "auto-accept-edits" | "approval-required";

export type MobileSlackAccess =
  | { readonly kind: "linked_only" }
  | { readonly kind: "workspace"; readonly mode: MobileSlackAccessMode | "other" };

const ACCESS_MODES: ReadonlySet<string> = new Set<MobileSlackAccessMode>(["full-access", "auto", "auto-accept-edits", "approval-required"]);

function isAccessMode(mode: string): mode is MobileSlackAccessMode {
  return ACCESS_MODES.has(mode);
}

/** Who may use the bot from Slack and with what mode, as the computer's settings say (the desktop saves Full Access by default). */
export function mobileSlackAccess(config: SlackConnectionConfig): MobileSlackAccess {
  if (config.authMode !== "workspace") return { kind: "linked_only" };
  const mode = config.unlinkedRuntimeModeCeiling;
  return { kind: "workspace", mode: isAccessMode(mode) ? mode : "other" };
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

