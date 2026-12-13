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

import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";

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

function slackConnectionStatusLabel(status: SlackConnectionStatus, gt: SafeGTFn): string {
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

/** Home's Channels row and the screen's first line. */
export function mobileSlackStatusText(
  state: MobileSlackState | null,
  gt: SafeGTFn = fallbackTranslate,
): string {
  if (state === null) return gt("Checking...");
  switch (state.kind) {
    case "no_computer":
      return gt("No computer paired");
    case "offline":
      return gt("Computer offline");
    case "checking":
      return gt("Checking...");
    case "unsupported":
      return gt("Not available on this computer");
    case "desktop_only":
      return gt("Set up in the desktop app");
    case "error":
      return gt("Couldn't read Slack settings");
    case "ready":
      return mobileSlackNeedsSetup(state.config)
        ? gt("Not set up")
        : slackConnectionStatusLabel(state.config?.status ?? "disabled", gt);
  }
}

function slackConnectionErrorLabel(code: string, gt: SafeGTFn): string | null {
  switch (code) {
    case "token_revoked":
      return gt("Slack revoked the token. Paste a new one.");
    case "app_uninstalled":
      return gt("The Slack app was uninstalled from the workspace.");
    case "invalid_token":
      return gt("Slack rejected the token.");
    case "missing_token":
      return gt("A token is missing.");
    case "owner_missing":
      return gt("The computer has no owner account for Slack.");
    case "workspace_mismatch":
      return gt("The tokens belong to different workspaces.");
    case "lease_conflict":
      return gt("Another computer holds the Slack connection.");
    default:
      return null;
  }
}
const RAW_TOKEN = /\b(?:xapp|xoxb|xoxp|xoxe|xoxa)-/i;

/** The host's redacted error in words; anything token-shaped is never shown. */
export function mobileSlackErrorText(
  lastError: string | null | undefined,
  gt: SafeGTFn = fallbackTranslate,
): string | null {
  const trimmed = lastError?.trim();
  if (!trimmed) return null;
  const known = slackConnectionErrorLabel(trimmed, gt);
  if (known) return known;
  return RAW_TOKEN.test(trimmed)
    ? gt("Slack rejected the credentials.")
    : redactSlackSecrets(trimmed);
}

