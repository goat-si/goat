// @vitest-environment jsdom
// Settings › Channels (Slack) on the phone: the honest desktop-only state with the manifest tools, the setup notice that
// sends token entry to the desktop app, and the live panel's token-free ops (Test ping, Reconnect, link code, Unlink).
import { slackManifestBundle } from "@goat2/client/slack-channel";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  openURL: vi.fn<(url: string) => Promise<void>>(),
  copy: vi.fn<(value: string, options?: object) => Promise<boolean>>(),
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: { children?: ReactNode; testID?: string }) => <div data-testid={props.testID}>{props.children}</div>,
  Text: (props: { children?: ReactNode; testID?: string; accessibilityRole?: string }) => (
    <span data-testid={props.testID} data-error={props.accessibilityRole === "alert" ? "true" : undefined}>{props.children}</span>
  ),
  Pressable: (props: { children?: ReactNode; onPress?: () => void; disabled?: boolean; accessibilityLabel?: string; testID?: string; accessibilityState?: { selected?: boolean } }) => (
    <button
      type="button" data-testid={props.testID} aria-label={props.accessibilityLabel} disabled={props.disabled}
      aria-pressed={props.accessibilityState?.selected} onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
  TextInput: (props: { accessibilityLabel: string; value: string; testID?: string; onChangeText: (text: string) => void }) => (
    <input aria-label={props.accessibilityLabel} data-testid={props.testID} value={props.value} onChange={(e) => props.onChangeText(e.target.value)} />
  ),
  Linking: { openURL: mocks.openURL },
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; testID?: string; accessibilityRole?: string }) => (
    <span data-testid={props.testID} data-error={props.accessibilityRole === "alert" ? "true" : undefined}>{props.children}</span>
  ),
}));
vi.mock("../../lib/copyTextWithHaptic", () => ({ tryCopyTextWithHaptic: mocks.copy }));
vi.mock("../../components/ui/ScreenScrollView", () => ({ ScreenScrollView: (p: { children?: ReactNode }) => <div>{p.children}</div> }));
vi.mock("./components/SettingsScreen", () => ({ SettingsScreen: (p: { children?: ReactNode }) => <div>{p.children}</div> }));
vi.mock("../goat-bot/useMobileGoatBotHomeMode", () => ({ useMobileGoatBotHomeMode: () => ({ environments: [], botRef: null }) }));
vi.mock("../goat-bot/goatBotHomeMode", () => ({ pickMobileGoatBotHomeEnvironment: () => null }));
vi.mock("./useMobileSlackChannel", () => ({ useMobileSlackChannel: () => ({ state: null, refresh: () => {}, run: async () => ({ ok: false }) }) }));
vi.mock("./useMobileBotChannels", () => ({
  useMobileBotChannels: () => ({
    state: null,
    legacySlack: { state: null, refresh: () => {}, run: async () => ({ ok: false }) },
    refresh: () => {},
    run: async () => ({ ok: false, reason: "test", message: "not mocked" }),
    connectPlatform: async () => ({ ok: false, errorCode: "cancelled", message: "Cancelled" }),
  }),
}));
vi.mock("../goat-bot/MobileBotSvgChips", () => ({
  MobileSlackLogo: (p: { testID?: string }) => <i data-slack-logo="" data-testid={p.testID} />,
  MobileDiscordLogo: (p: { testID?: string }) => <i data-discord-logo="" data-testid={p.testID} />,
  MobileTelegramLogo: (p: { testID?: string }) => <i data-telegram-logo="" data-testid={p.testID} />,
  MobileChannelPlatformLogo: (p: { platform: string; testID?: string }) => (
    <i data-platform-logo={p.platform} data-testid={p.testID} />
  ),
}));

import { MobileBotChannelsBody, MobileSlackChannelBody } from "./SettingsChannelsRouteScreen";
import { MobileSlackScopeNotice } from "./MobileSlackParts";
import { parseBotChannelOAuthCallback } from "./mobileBotChannels";
import type { MobileBotChannels } from "./useMobileBotChannels";
import type { MobileSlackChannel } from "./useMobileSlackChannel";
import type { ChannelConnectionConfig } from "@goat2/client/bot-channels";

Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });

const mounted: Array<{ root: ReturnType<typeof createRoot>; el: HTMLDivElement }> = [];
async function mount(node: ReactNode) {
  const el = document.createElement("div");
  document.body.append(el);
  const root = createRoot(el);
  await act(async () => root.render(node));
  mounted.push({ root, el });
  return el;
}
afterEach(async () => {
  for (const { root, el } of mounted.splice(0)) {
    await act(async () => root.unmount());
    el.remove();
  }
  mocks.openURL.mockReset();
  mocks.copy.mockReset();
});
const byTestId = (el: HTMLElement, id: string) => el.querySelector<HTMLElement>('[data-testid="' + id + '"]');
const press = async (node: HTMLElement | null) => {
  expect(node).not.toBeNull();
  await act(async () => node?.click());
};
const tok = (prefix: string) => [prefix, "1111", "2222", "abcdef"].join("-");
const CONFIG = {
  connectionId: "slack-main", enabled: true, hasAppToken: true, hasBotToken: true, hasSigningSecret: false,
  teamId: "T01WORK", botUserId: "U01BOT", authMode: "linked" as const, unlinkedRuntimeModeCeiling: "approval-required" as const,
  channelScope: "all" as const, allowedChannelIds: [], botBindings: [], status: "connected" as const,
};
const slack = (state: MobileSlackChannel["state"], run: MobileSlackChannel["run"] = vi.fn()): MobileSlackChannel => ({ state, refresh: vi.fn(), run });

describe("Settings › Channels (Slack) on the phone", () => {
  it("distinguishes unknown, required, feature and complete scope reports", async () => {
    const unknown = await mount(<MobileSlackScopeNotice />);
    expect(byTestId(unknown, "slack-scope-unknown")?.textContent).toContain("not checked yet");
    const required = await mount(<MobileSlackScopeNotice report={{ granted: [], missingRequired: ["chat:write"], missingFeature: [] }} />);
    expect(byTestId(required, "slack-scope-required")?.textContent).toContain("cannot answer");
    const feature = await mount(<MobileSlackScopeNotice report={{ granted: [], missingRequired: [], missingFeature: ["users:read"] }} />);
    expect(byTestId(feature, "slack-scope-feature")?.textContent).toContain("People lookup");
    const complete = await mount(<MobileSlackScopeNotice report={{ granted: [], missingRequired: [], missingFeature: [] }} />);
    expect(byTestId(complete, "slack-scope-complete")?.textContent).toContain("All permissions present");
  });
  it("heads the screen with Slack's logo and says who may use the bot and with what mode (Full Access by default)", async () => {
    const linked = await mount(<MobileSlackChannelBody slack={slack({ kind: "ready", computer: "Studio", config: CONFIG, linkedUsers: [] })} />);
    expect(byTestId(linked, "slack-logo")?.hasAttribute("data-slack-logo")).toBe(true);
    expect(byTestId(linked, "slack-access-text")?.textContent).toBe("Linked accounts only");
    const workspace = { ...CONFIG, authMode: "workspace" as const, unlinkedRuntimeModeCeiling: "full-access" as const };
    const open = await mount(<MobileSlackChannelBody slack={slack({ kind: "ready", computer: "Studio", config: workspace, linkedUsers: [] })} />);
    expect(byTestId(open, "slack-access-text")?.textContent).toBe("Everyone in the workspace: Full Access");
    const unset = await mount(<MobileSlackChannelBody slack={slack({ kind: "desktop_only", computer: "Studio" })} />);
    expect(byTestId(unset, "slack-access-text")).toBeNull();
  });

  it("on a host that keeps Slack on its desktop app: says so, offers the manifest tools, and no token fields", async () => {
    mocks.openURL.mockResolvedValue(undefined);
    mocks.copy.mockResolvedValue(true);
    const el = await mount(<MobileSlackChannelBody slack={slack({ kind: "desktop_only", computer: "Studio" })} />);
    expect(byTestId(el, "slack-status-text")?.textContent).toBe("Studio: Set up in the desktop app");
    expect(byTestId(el, "slack-notice-desktop_only")?.textContent).toContain("Settings › Channels › Slack");
    expect(byTestId(el, "slack-token-entry")).toBeNull();
    expect(byTestId(el, "slack-setup-steps")?.textContent).toContain("connections:write");

    await press(byTestId(el, "slack-create-app"));
    expect(mocks.openURL).toHaveBeenCalledWith(slackManifestBundle("recommended").createUrl);
    await press(byTestId(el, "slack-preset-minimal"));
    await press(byTestId(el, "slack-copy-yaml"));
    expect(mocks.copy.mock.calls[0]?.[0]).toBe(slackManifestBundle("minimal").yaml);
    expect(byTestId(el, "slack-manifest-feedback")?.textContent).toBe("Copied the manifest YAML.");
  });

  it("says plainly when the computer is offline or has no Slack", async () => {
    const offline = await mount(<MobileSlackChannelBody slack={slack({ kind: "offline", computer: "Studio" })} />);
    expect(byTestId(offline, "slack-notice-offline")?.textContent).toContain("Studio is offline");
    expect(byTestId(offline, "slack-manifest-card")).toBeNull();
    const none = await mount(<MobileSlackChannelBody slack={slack({ kind: "unsupported", computer: "Old" })} />);
    expect(byTestId(none, "slack-notice-unsupported")?.textContent).toContain("Update GOAT");
  });

  it("on a live host before setup: points to the desktop app for tokens, offers the manifest tools, never configure", async () => {
    const run = vi.fn<MobileSlackChannel["run"]>();
    const el = await mount(<MobileSlackChannelBody slack={slack({ kind: "ready", computer: "Studio", config: null, linkedUsers: [] }, run)} />);
    expect(byTestId(el, "slack-status-text")?.textContent).toBe("Studio: Not set up");
    expect(byTestId(el, "slack-manifest-card")).not.toBeNull();
    const notice = byTestId(el, "slack-notice-setup")?.textContent ?? "";
    expect(notice).toContain("desktop app on Studio: Settings › Channels › Slack");
    expect(notice).toContain("Test ping, Reconnect and link codes work here");
    // No token fields and no Connect: configure is LocalUiOnly on the phone socket (phone.rs slack_channel_policy).
    expect(byTestId(el, "slack-token-entry")).toBeNull();
    expect(byTestId(el, "slack-connect")).toBeNull();
    expect(el.querySelector("input")).toBeNull();
    expect(run).not.toHaveBeenCalled();
  });

  it("before setup with one token stored: still no token entry on the phone", async () => {
    const run = vi.fn<MobileSlackChannel["run"]>();
    const half = { ...CONFIG, hasBotToken: false, status: "disabled" as const };
    const el = await mount(<MobileSlackChannelBody slack={slack({ kind: "ready", computer: "Studio", config: half, linkedUsers: [] }, run)} />);
    expect(byTestId(el, "slack-notice-setup")).not.toBeNull();
    expect(byTestId(el, "slack-token-entry")).toBeNull();
    expect(byTestId(el, "slack-disconnect")).toBeNull();
    expect(run).not.toHaveBeenCalled();
  });

  it("on a live configured host: link code with Copy \"link CODE\", ping, and unlink", async () => {
    mocks.copy.mockResolvedValue(true);
    const run = vi.fn<MobileSlackChannel["run"]>().mockImplementation(async (op) =>
      op.op === "issue_link_code"
        ? { ok: true, result: { config: CONFIG, linkedUsers: [], linkCode: { code: "GOAT-7X9K", expiresAt: "2026-12-05T12:15:00Z" } } }
        : op.op === "test_ping"
          ? { ok: true, result: { config: CONFIG, linkedUsers: [], ping: { ok: true, ready: true, status: "connected", message: "", latencyMs: 42 } } }
          : { ok: true, result: { config: CONFIG, linkedUsers: [] } },
    );
    const users = [{ slackUserId: "U01ALICE", teamId: "T01WORK", goatAccountId: "acct-alice", linkedAt: "2026-12-01T00:00:00Z" }];
    const el = await mount(<MobileSlackChannelBody slack={slack({ kind: "ready", computer: "Studio", config: CONFIG, linkedUsers: users }, run)} />);
    expect(byTestId(el, "slack-status-text")?.textContent).toBe("Studio: Connected");
    expect(byTestId(el, "slack-status")?.textContent).toContain("T01WORK");
    expect(byTestId(el, "slack-manifest-card")).toBeNull();
    // Disconnect is LocalUiOnly on the phone socket: no button, a calm pointer to the desktop app instead.
    expect(byTestId(el, "slack-disconnect")).toBeNull();
    expect(byTestId(el, "slack-desktop-hint")?.textContent).toContain("desktop app on Studio");

    await press(byTestId(el, "slack-generate"));
    expect(run).toHaveBeenCalledWith({ op: "issue_link_code", connectionId: "slack-main" });
    expect(byTestId(el, "slack-link-code")?.textContent).toContain("link GOAT-7X9K");
    await press(byTestId(el, "slack-copy-link"));
    expect(mocks.copy.mock.calls.at(-1)?.[0]).toBe("link GOAT-7X9K");
    expect(byTestId(el, "slack-copy-feedback")?.textContent).toContain("Copied");

    await press(byTestId(el, "slack-ping"));
    expect(byTestId(el, "slack-action-feedback")?.textContent).toBe("Slack answered in 42 ms.");

    await press(byTestId(el, "slack-reconnect"));
    expect(run).toHaveBeenCalledWith({ op: "reconnect", connectionId: "slack-main" });
    expect(byTestId(el, "slack-action-feedback")?.textContent).toBe("Reconnect requested.");

    await press(byTestId(el, "slack-unlink-U01ALICE"));
    expect(run).toHaveBeenCalledWith({ op: "unlink_user", connectionId: "slack-main", slackUserId: "U01ALICE" });
    const sent = run.mock.calls.map(([op]) => op.op);
    expect(sent).toEqual(["issue_link_code", "test_ping", "reconnect", "unlink_user"]);
    expect(sent).not.toContain("configure");
    expect(sent).not.toContain("disconnect");
  });

  it("shows a failed ping as an error and never shows token-shaped text from the computer", async () => {
    const leaked = "bad auth " + tok("xoxb");
    const run = vi.fn<MobileSlackChannel["run"]>()
      .mockResolvedValueOnce({ ok: true, result: { config: CONFIG, linkedUsers: [], ping: { ok: false, ready: false, status: "error", message: leaked } } })
      .mockResolvedValueOnce({ ok: false, reason: "failed", message: leaked });
    const el = await mount(<MobileSlackChannelBody slack={slack({ kind: "ready", computer: "Studio", config: CONFIG, linkedUsers: [] }, run)} />);
    await press(byTestId(el, "slack-ping"));
    expect(byTestId(el, "slack-action-feedback")?.getAttribute("data-error")).toBe("true");
    expect(byTestId(el, "slack-action-feedback")?.textContent).toBe("bad auth [redacted]");
    expect(el.textContent).not.toContain(tok("xoxb"));
    await press(byTestId(el, "slack-reconnect"));
    expect(byTestId(el, "slack-action-feedback")?.textContent).toBe("bad auth [redacted]");
    expect(el.textContent).not.toContain(tok("xoxb"));
  });

  it("saves the agent tools with the token-free op, checks history channels, and keeps the manifest in sync", async () => {
    mocks.openURL.mockResolvedValue(undefined);
    const run = vi.fn<MobileSlackChannel["run"]>().mockResolvedValue({ ok: true, result: { config: CONFIG, linkedUsers: [] } });
    const el = await mount(<MobileSlackChannelBody slack={slack({ kind: "ready", computer: "Studio", config: CONFIG, linkedUsers: [] }, run)} />);
    expect(byTestId(el, "slack-tool-opt-ins")).not.toBeNull();
    expect((byTestId(el, "slack-tools-save") as HTMLButtonElement).disabled).toBe(true);
    expect(byTestId(el, "slack-history-channels")).toBeNull();
    await press(byTestId(el, "slack-tool-members"));
    await press(byTestId(el, "slack-tool-history"));
    const input = byTestId(el, "slack-history-input") as HTMLInputElement;
    const typeInto = async (value: string) => act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await typeInto("#general");
    await press(byTestId(el, "slack-history-add"));
    expect(byTestId(el, "slack-tools-feedback")?.textContent).toBe("Use a Slack channel ID that starts with C or G.");
    await typeInto("c0123456789");
    await press(byTestId(el, "slack-history-add"));
    expect(byTestId(el, "slack-history-channel-C0123456789")).not.toBeNull();
    await press(byTestId(el, "slack-tool-search"));
    expect(byTestId(el, "slack-search-token-note")?.textContent).toContain("GOAT desktop app");
    await press(byTestId(el, "slack-tools-manifest-toggle"));
    await press(byTestId(el, "slack-create-app"));
    const opened = decodeURIComponent(String(mocks.openURL.mock.calls[0]?.[0]));
    expect(opened).toContain('"users:read.email"');
    expect(opened).toContain('"search:read"');
    await press(byTestId(el, "slack-tools-save"));
    expect(run).toHaveBeenCalledWith({
      op: "set_tool_opt_ins",
      connectionId: "slack-main",
      toolOptIns: { members: true, history: true, historyChannelIds: ["C0123456789"], search: true },
    });
    expect(byTestId(el, "slack-tools-feedback")?.textContent).toBe("Agent tools saved.");
    expect(run.mock.calls.map(([op]) => op.op)).not.toContain("configure");
  });
});

const UNIFIED_SLACK: ChannelConnectionConfig = {
  connectionId: "slack-ws-1",
  platform: "slack",
  mode: "oauthManaged",
  enabled: true,
  status: "connected",
  displayName: "Acme Corp",
  externalScopeId: "T01ACME",
  hasAppToken: false,
  hasBotToken: true,
  hasUserToken: false,
  hasSigningSecret: false,
  hasPublicKey: false,
  authMode: "linked",
  unlinkedRuntimeModeCeiling: "approval-required",
  channelScope: "all",
  allowedScopeIds: [],
  botBindings: [],
  attachmentCapability: { inboundDirect: false, outboundDirect: false },
};

const UNIFIED_DISCORD: ChannelConnectionConfig = {
  connectionId: "discord-guild-1",
  platform: "discord",
  mode: "byob",
  enabled: true,
  status: "connected",
  displayName: "Ops Guild",
  externalScopeId: "998877",
  hasAppToken: false,
  hasBotToken: true,
  hasUserToken: false,
  hasSigningSecret: false,
  hasPublicKey: true,
  authMode: "workspace",
  unlinkedRuntimeModeCeiling: "full-access",
  channelScope: "all",
  allowedScopeIds: [],
  botBindings: [],
  attachmentCapability: { inboundDirect: true, outboundDirect: true },
};

function makeUnified(
  state: MobileBotChannels["state"],
  overrides?: Partial<MobileBotChannels>,
): MobileBotChannels {
  return {
    state,
    legacySlack: slack(null),
    refresh: vi.fn(),
    run: vi.fn(async () => ({ ok: false as const, reason: "test", message: "not mocked" })),
    connectPlatform: vi.fn(async () => ({
      ok: false as const,
      errorCode: "cancelled" as const,
      message: "Cancelled",
    })),
    ...overrides,
  };
}

describe("Settings › Channels (3-platform unified Slack / Discord / Telegram)", () => {
  it("shows each scope state on its unified Slack connection only", async () => {
    const reports = [undefined, { granted: [], missingRequired: ["chat:write"], missingFeature: [] }, { granted: [], missingRequired: [], missingFeature: ["users:read"] }, { granted: [], missingRequired: [], missingFeature: [] }];
    const connections = reports.map((scopeReport, index) => ({ ...UNIFIED_SLACK, connectionId: `scope-${index}`, ...(scopeReport ? { scopeReport } : {}) }));
    const el = await mount(<MobileBotChannelsBody channels={makeUnified({ kind: "ready", computer: "Studio", connections: [...connections, UNIFIED_DISCORD], linkedUsersByConnection: {} })} />);
    for (const [index, state] of ["unknown", "required", "feature", "complete"].entries()) {
      expect(byTestId(el, `channel-connection-scope-${index}`)?.querySelector(`[data-testid="slack-scope-${state}"]`)).toBeTruthy();
    }
    expect(byTestId(el, "channel-connection-discord-guild-1")?.querySelector('[data-testid="slack-scope-unknown"]')).toBeNull();
  });
  it("handles no_computer, offline, error + retry, and legacy_slack fallback cleanly", async () => {
    const noComp = await mount(<MobileBotChannelsBody channels={makeUnified({ kind: "no_computer" })} />);
    expect(byTestId(noComp, "channels-notice-no_computer")?.textContent).toContain("Slack, Discord, or Telegram");

    const offline = await mount(<MobileBotChannelsBody channels={makeUnified({ kind: "offline", computer: "Studio" })} />);
    expect(byTestId(offline, "channels-notice-offline")?.textContent).toContain("Studio is offline");

    const refresh = vi.fn();
    const err = await mount(<MobileBotChannelsBody channels={makeUnified({ kind: "error", computer: "Studio", message: "Channel read failed" }, { refresh })} />);
    expect(byTestId(err, "channels-notice-error")?.textContent).toBe("Channel read failed");
    await press(byTestId(err, "channels-retry"));
    expect(refresh).toHaveBeenCalledTimes(1);

    const legacy = await mount(
      <MobileBotChannelsBody
        channels={makeUnified(
          { kind: "legacy_slack", computer: "Studio" },
          { legacySlack: slack({ kind: "desktop_only", computer: "Studio" }) },
        )}
      />,
    );
    expect(byTestId(legacy, "slack-status-text")?.textContent).toBe("Studio: Set up in the desktop app");
  });

  it("renders Slack, Discord, and Telegram cards, multi-workspace pills, file capability notes, and platform filter", async () => {
    mocks.copy.mockResolvedValue(true);
    const run = vi.fn<MobileBotChannels["run"]>().mockImplementation(async (op) => {
      if (op.op === "test_ping") {
        return {
          ok: true,
          result: {
            kind: "ping",
            ping: { ok: true, ready: true, status: "connected", message: "", latencyMs: 18 },
          },
        };
      }
      if (op.op === "issue_link_code") {
        return {
          ok: true,
          result: {
            kind: "link_code",
            linkCode: { code: "GOAT-9Z1A", expiresAt: "2026-12-12T10:00:00Z" },
          },
        };
      }
      return {
        ok: true,
        result: { kind: "connection", connection: UNIFIED_SLACK, linkedUsers: [] },
      };
    });

    const el = await mount(
      <MobileBotChannelsBody
        channels={makeUnified(
          {
            kind: "ready",
            computer: "Mac Studio",
            connections: [UNIFIED_SLACK, UNIFIED_DISCORD],
            linkedUsersByConnection: {
              "slack-ws-1": [
                {
                  externalUserId: "U_ALICE",
                  goatAccountId: "acct-alice",
                  linkedAt: "2026-12-10T00:00:00Z",
                  displayName: "Alice",
                },
              ],
            },
          },
          { run },
        )}
      />,
    );

    expect(byTestId(el, "channels-computer-header")?.textContent).toBe("Mac Studio");
    expect(byTestId(el, "channels-summary-status")?.textContent).toBe("2 connected channels");
    expect(byTestId(el, "channel-platform-slack")).not.toBeNull();
    expect(byTestId(el, "channel-platform-discord")).not.toBeNull();
    expect(byTestId(el, "channel-platform-telegram")).not.toBeNull();

    // Multi-workspace Slack CTA allows adding another workspace; Telegram offers Connect Telegram.
    expect(byTestId(el, "channel-connect-slack")?.textContent).toBe("Add Slack Workspace");
    expect(byTestId(el, "channel-connect-discord")?.textContent).toBe("Add Discord Server");
    expect(byTestId(el, "channel-connect-telegram")?.textContent).toBe("Connect Telegram");

    // Mode pills, status pills, and explicit Managed vs BYOB file capability notes.
    expect(byTestId(el, "channel-mode-slack-ws-1")?.textContent).toBe("1-Click OAuth");
    expect(byTestId(el, "channel-status-slack-ws-1")?.textContent).toBe("Connected");
    expect(byTestId(el, "channel-files-slack-ws-1")?.textContent).toContain("0 B bridge egress");
    expect(byTestId(el, "channel-mode-discord-guild-1")?.textContent).toBe("BYOB");
    expect(byTestId(el, "channel-files-discord-guild-1")?.textContent).toContain(
      "Direct inbound and outbound file transfers enabled",
    );
    expect(byTestId(el, "channel-desktop-note-slack")?.textContent).toContain("GOAT desktop app");

    // Ping, Link code + Copy, Unlink.
    await press(byTestId(el, "channel-ping-slack-ws-1"));
    expect(byTestId(el, "channel-feedback-slack-ws-1")?.textContent).toBe("Slack answered in 18 ms.");

    await press(byTestId(el, "channel-link-code-btn-slack-ws-1"));
    expect(byTestId(el, "channel-link-box-slack-ws-1")?.textContent).toContain("link GOAT-9Z1A");
    await press(byTestId(el, "channel-copy-link-slack-ws-1"));
    expect(mocks.copy.mock.calls.at(-1)?.[0]).toBe("link GOAT-9Z1A");

    await press(byTestId(el, "channel-unlink-slack-ws-1-U_ALICE"));
    expect(run).toHaveBeenCalledWith({
      op: "unlink_user",
      platform: "slack",
      connectionId: "slack-ws-1",
      externalUserId: "U_ALICE",
    });

    // Platform segmented filter hides non-matching platforms.
    await press(byTestId(el, "channels-filter-telegram"));
    expect(byTestId(el, "channel-platform-slack")).toBeNull();
    expect(byTestId(el, "channel-platform-discord")).toBeNull();
    expect(byTestId(el, "channel-platform-telegram")).not.toBeNull();
  });

  it("triggers 1-Click OAuth / deep-link connectPlatform for Slack, Discord, and Telegram", async () => {
    const connectPlatform = vi
      .fn<MobileBotChannels["connectPlatform"]>()
      .mockResolvedValueOnce({ ok: true, kind: "oauth_completed", connection: UNIFIED_SLACK })
      .mockResolvedValueOnce({
        ok: true,
        kind: "telegram_deeplink",
        botHandle: "trygoat_ai_bot",
        authorizeUrl: "https://t.me/trygoat_ai_bot?start=nonce123",
      });

    const el = await mount(
      <MobileBotChannelsBody
        channels={makeUnified(
          {
            kind: "ready",
            computer: "Studio",
            connections: [],
            linkedUsersByConnection: {},
          },
          { connectPlatform },
        )}
      />,
    );

    await press(byTestId(el, "channel-connect-slack"));
    expect(connectPlatform).toHaveBeenCalledWith("slack");
    expect(byTestId(el, "channel-connect-feedback-slack")?.textContent).toBe("Connected Acme Corp.");

    await press(byTestId(el, "channel-connect-telegram"));
    expect(connectPlatform).toHaveBeenCalledWith("telegram");
    expect(byTestId(el, "channel-connect-feedback-telegram")?.textContent).toContain("@trygoat_ai_bot");
    expect(byTestId(el, "channel-refresh-telegram")).not.toBeNull();
  });

  it("verifies parseBotChannelOAuthCallback against both bridge handoff+state_ref and code+state callbacks", () => {
    const redirect = "goat2://oauth/callback";
    const hostState = "host_state_0123456789abcdef";

    expect(
      parseBotChannelOAuthCallback(
        `${redirect}?handoff=hf_secret_123&platform=discord&state_ref=jti_1`,
        redirect,
        hostState,
      ),
    ).toEqual({ ok: true, state: hostState, handoffCode: "hf_secret_123" });

    expect(
      parseBotChannelOAuthCallback(
        `${redirect}?code=oauth_code_1&state=${hostState}`,
        redirect,
        hostState,
      ),
    ).toEqual({ ok: true, state: hostState, handoffCode: "oauth_code_1" });

    expect(
      parseBotChannelOAuthCallback(
        `evil://oauth/callback?handoff=hf_1&state_ref=jti_1`,
        redirect,
        hostState,
      ).ok,
    ).toBe(false);

    expect(
      parseBotChannelOAuthCallback(
        `${redirect}?handoff=hf_1&state=wrong_state_value_000000`,
        redirect,
        hostState,
      ).ok,
    ).toBe(false);
  });
});
