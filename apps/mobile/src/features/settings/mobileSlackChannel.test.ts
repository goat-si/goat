import { slackManifestBundle } from "@goat/client-runtime/goat2/slack-channel";
import { describe, expect, it } from "vite-plus/test";

import {
  mobileSlackAvailabilityState,
  mobileSlackConfigureOp,
  mobileSlackErrorText,
  mobileSlackNeedsSetup,
  mobileSlackStatusText,
  mobileSlackTokensProblem,
} from "./mobileSlackChannel";

const tok = (prefix: string) => [prefix, "1111", "2222", "abcdef"].join("-");
const CONFIG = {
  connectionId: "slack-main", enabled: true, hasAppToken: true, hasBotToken: true, hasSigningSecret: false,
  teamId: "T01", botUserId: "U01", authMode: "workspace" as const, unlinkedRuntimeModeCeiling: "auto" as const,
  channelScope: "listed" as const, allowedChannelIds: ["C0123456789"], botBindings: [{ channelId: "C0123456789", botId: "b1" }],
  status: "connected" as const,
};

describe("mobile Slack channel model", () => {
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

  it("configures with both tokens and keeps the connection's policy; a new one starts linked-only", () => {
    expect(mobileSlackConfigureOp(CONFIG, { appToken: " " + tok("xapp") + " ", botToken: "" })).toEqual({
      op: "configure", connectionId: "slack-main", enabled: true, authMode: "workspace", unlinkedRuntimeModeCeiling: "auto",
      channelScope: "listed", allowedChannelIds: ["C0123456789"], botBindings: [{ channelId: "C0123456789", botId: "b1" }],
      credentials: { appToken: tok("xapp"), clearCredentials: false },
    });
    expect(mobileSlackConfigureOp(null, { appToken: tok("xapp"), botToken: tok("xoxb") })).toMatchObject({
      enabled: true, authMode: "linked", unlinkedRuntimeModeCeiling: "approval-required", channelScope: "all",
      credentials: { appToken: tok("xapp"), botToken: tok("xoxb") },
    });
  });

  it("blocks Connect without both tokens or with the wrong prefixes, naming kinds only", () => {
    expect(mobileSlackTokensProblem(null, { appToken: tok("xapp"), botToken: "" })).toContain("Add both");
    expect(mobileSlackTokensProblem(null, { appToken: tok("xapp"), botToken: tok("xoxp") })).toBe("The Bot Token starts with xoxb-.");
    expect(mobileSlackTokensProblem(null, { appToken: tok("xapp"), botToken: tok("xoxb") })).toBeNull();
    expect(mobileSlackTokensProblem(CONFIG, { appToken: "", botToken: "" })).toBeNull();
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

