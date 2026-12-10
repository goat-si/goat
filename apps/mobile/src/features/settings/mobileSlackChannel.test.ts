import { slackManifestBundle } from "@goat2/client/slack-channel";
import { describe, expect, it } from "vite-plus/test";

import {
  isMobileSlackPhoneOp,
  mobileSlackAvailabilityState,
  mobileSlackAccess,
  mobileSlackErrorText,
  mobileSlackNeedsSetup,
  mobileSlackStatusText,
} from "./mobileSlackChannel";

const tok = (prefix: string) => [prefix, "1111", "2222", "abcdef"].join("-");
const CONFIG = {
  connectionId: "slack-main", enabled: true, hasAppToken: true, hasBotToken: true, hasSigningSecret: false,
  teamId: "T01", botUserId: "U01", authMode: "workspace" as const, unlinkedRuntimeModeCeiling: "auto" as const,
  channelScope: "listed" as const, allowedChannelIds: ["C0123456789"], botBindings: [{ channelId: "C0123456789", botId: "b1" }],
  status: "connected" as const,
};

describe("mobile Slack channel model", () => {
  it("names who may use the bot from Slack: linked accounts only, or the workspace with its mode", () => {
    expect(mobileSlackAccess({ ...CONFIG, authMode: "linked" })).toEqual({ kind: "linked_only" });
    expect(mobileSlackAccess(CONFIG)).toEqual({ kind: "workspace", mode: "auto" });
    expect(mobileSlackAccess({ ...CONFIG, unlinkedRuntimeModeCeiling: "full-access" })).toEqual({ kind: "workspace", mode: "full-access" });
    expect(mobileSlackAccess({ ...CONFIG, unlinkedRuntimeModeCeiling: "future-mode" })).toEqual({ kind: "workspace", mode: "other" });
  });

  it("reads settings only from a host whose phone socket serves Slack", () => {
    expect(mobileSlackAvailabilityState("Mac", "phone", true)).toBe("read_settings");
    expect(mobileSlackAvailabilityState("Mac", "desktop_only", true)).toEqual({ kind: "desktop_only", computer: "Mac" });
    expect(mobileSlackAvailabilityState("Mac", "unsupported", false)).toEqual({ kind: "unsupported", computer: "Mac" });
    // A session without the methods (a GOAT 1 server) that runs Slack: set up on the desktop.
    expect(mobileSlackAvailabilityState("Mac", null, true)).toEqual({ kind: "desktop_only", computer: "Mac" });
    expect(mobileSlackAvailabilityState("Mac", null, false)).toEqual({ kind: "unsupported", computer: "Mac" });
  });

  it("needs setup until both tokens are stored, and says the status in words", () => {
    expect(mobileSlackNeedsSetup(null)).toBe(true);
    expect(mobileSlackNeedsSetup({ ...CONFIG, hasAppToken: false })).toBe(true);
    expect(mobileSlackNeedsSetup(CONFIG)).toBe(false);
    expect(mobileSlackStatusText({ kind: "desktop_only", computer: "Mac" })).toBe("Set up in the desktop app");
    expect(mobileSlackStatusText({ kind: "ready", computer: "Mac", config: null, linkedUsers: [] })).toBe("Not set up");
    expect(mobileSlackStatusText({ kind: "ready", computer: "Mac", config: CONFIG, linkedUsers: [] })).toBe("Connected");
  });

  it("sends only the token-free ops the phone socket allows (phone.rs slack_channel_policy)", () => {
    const id = "slack-main";
    expect(isMobileSlackPhoneOp({ op: "get_settings" })).toBe(true);
    expect(isMobileSlackPhoneOp({ op: "list_channels" })).toBe(true);
    expect(isMobileSlackPhoneOp({ op: "test_ping", connectionId: id })).toBe(true);
    expect(isMobileSlackPhoneOp({ op: "reconnect", connectionId: id })).toBe(true);
    expect(isMobileSlackPhoneOp({ op: "issue_link_code", connectionId: id })).toBe(true);
    expect(isMobileSlackPhoneOp({ op: "unlink_user", connectionId: id, slackUserId: "U1" })).toBe(true);
    expect(isMobileSlackPhoneOp({ op: "disconnect", connectionId: id })).toBe(false);
    expect(isMobileSlackPhoneOp({
      op: "configure", connectionId: id, enabled: true, authMode: "linked", unlinkedRuntimeModeCeiling: "approval-required",
      channelScope: "all", allowedChannelIds: [], botBindings: [], credentials: { botToken: tok("xoxb"), clearCredentials: false },
    })).toBe(false);
  });

  it("never shows a token-shaped error", () => {
    expect(mobileSlackErrorText("invalid_token")).toBe("Slack rejected the token.");
    expect(mobileSlackErrorText("bad " + tok("xoxb"))).toBe("Slack rejected the credentials.");
  });

  it("uses the same manifest as the desktop", () => {
    const bundle = slackManifestBundle("recommended");
    expect(bundle.yaml).toContain("agent_view:");
    expect(bundle.yaml).not.toContain("assistant_view");
  });
});

