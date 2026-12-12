// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChannelConnectionConfig } from "@goat2/contracts-rs";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import type { BotChannelHostPort, BotChannelHostState } from "./botChannelHostAdapter.ts";
import { ChannelsSettingsMain } from "./ChannelsSettingsPage.tsx";
import type { SlackChannelList, SlackHostPort, SlackHostSnapshot, SlackHostState } from "./slackHostAdapter.ts";
import type { SlackConnectionConfig, SlackSettingsSavePayload } from "./slackSettingsModel.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

async function mount(node: React.ReactElement) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function setInputValue(input: HTMLInputElement, value: string): void {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  descriptor?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
}

function config(overrides: Partial<SlackConnectionConfig> = {}): SlackConnectionConfig {
  return {
    connectionId: "slack-default",
    enabled: true,
    hasAppToken: true,
    hasBotToken: true,
    hasSigningSecret: false,
    teamId: "T0123",
    botUserId: "U0BOT",
    authMode: "linked",
    unlinkedRuntimeModeCeiling: "approval-required",
    channelScope: "all",
    allowedChannelIds: [],
    botBindings: [],
    status: "connected",
    ...overrides,
  };
}

function channelConn(overrides: Partial<ChannelConnectionConfig> = {}): ChannelConnectionConfig {
  return {
    connectionId: "slack-ws-1",
    platform: "slack",
    mode: "oauthManaged",
    enabled: true,
    status: "connected",
    displayName: "Acme Workspace",
    externalScopeId: "T01ACME",
    botHandle: "@goat",
    hasAppToken: false,
    hasBotToken: true,
    hasUserToken: false,
    hasSigningSecret: false,
    hasPublicKey: false,
    authMode: "linked",
    unlinkedRuntimeModeCeiling: "full-access",
    channelScope: "all",
    allowedScopeIds: [],
    botBindings: [],
    attachmentCapability: { inboundDirect: true, outboundDirect: true },
    ...overrides,
  };
}

function slackPortMock(
  state: SlackHostState,
  after: SlackHostSnapshot = { config: config(), linkedUsers: [] },
  channels: SlackChannelList = { kind: "unavailable" },
): SlackHostPort & {
  readonly save: ReturnType<typeof vi.fn>;
  readonly listChannels: ReturnType<typeof vi.fn>;
} {
  return {
    load: vi.fn(async () => state),
    save: vi.fn(async (_payload: SlackSettingsSavePayload) => after),
    testPing: vi.fn(async () => ({ ping: { ok: true, latencyMs: 12 }, snapshot: after })),
    reconnect: vi.fn(async () => after),
    disconnect: vi.fn(async () => after),
    generateLinkCode: vi.fn(async () => ({ code: { code: "ABCD-1234", expiresAt: "2026-12-04T18:00:00Z" }, snapshot: after })),
    unlinkUser: vi.fn(async () => after),
    listChannels: vi.fn(async (_connectionId?: string) => channels),
    saveToolOptIns: vi.fn(async () => after),
    saveUserToken: vi.fn(async () => after),
  };
}

function botChannelPortMock(state: BotChannelHostState): BotChannelHostPort {
  const initial = state.kind === "ready" ? state.connections : [];
  return {
    load: vi.fn(async () => state),
    listConnections: vi.fn(async (platform) => (platform ? initial.filter((c) => c.platform === platform) : initial)),
    getConnection: vi.fn(async (_p, id) => ({
      connection: initial.find((c) => c.connectionId === id) ?? channelConn({ connectionId: id }),
      linkedUsers: [],
    })),
    startOAuth: vi.fn(async ({ platform }) => ({
      authorizeUrl: platform === "telegram" ? "https://t.me/trygoat_ai_bot?start=st1" : `https://auth.trygoat.ai/${platform}?state=st1`,
      state: "st1",
      expiresAtMs: Date.now() + 60_000,
      ...(platform === "telegram" ? { deepLinkBotHandle: "@trygoat_ai_bot" } : {}),
      manualHandoffSupported: true,
    })),
    completeOAuth: vi.fn(async ({ platform }) => ({
      connection: channelConn({ connectionId: `${platform}-new`, platform, displayName: "New Workspace" }),
      linkedUsers: [],
    })),
    configureByob: vi.fn(async ({ platform }) => ({
      connection: channelConn({ connectionId: `${platform}-byob`, platform, mode: "byob" }),
      linkedUsers: [],
    })),
    updateRouting: vi.fn(async ({ connectionId, platform }) => ({
      connection: channelConn({ connectionId, platform }),
      linkedUsers: [],
    })),
    testPing: vi.fn(async () => ({
      ping: { ok: true, ready: true, status: "connected" as const, message: "Connected", latencyMs: 14 },
    })),
    reconnect: vi.fn(async (platform, connectionId) => ({
      connection: channelConn({ connectionId, platform, status: "connected" }),
      linkedUsers: [],
    })),
    disconnect: vi.fn(async (platform, connectionId) => ({
      connection: channelConn({ connectionId, platform, status: "disabled", enabled: false }),
      linkedUsers: [],
    })),
    removeConnection: vi.fn(async (_p, connectionId) => ({ connectionId })),
    issueLinkCode: vi.fn(async () => ({ code: "ABCD-9999", expiresAt: "2026-12-12T10:00:00Z" })),
    unlinkUser: vi.fn(async (platform, connectionId) => ({
      connection: channelConn({ connectionId, platform }),
      linkedUsers: [],
    })),
    listScopes: vi.fn(async () => []),
  };
}

describe("ChannelsSettingsMain", () => {
  it("renders unified Slack, Discord, and Telegram cards with live multi-platform summaries and opens each platform", async () => {
    setWebLocaleForTest("en");
    const botChannelPort = botChannelPortMock({
      kind: "ready",
      connections: [
        channelConn({ connectionId: "slack-1", platform: "slack", displayName: "Acme" }),
        channelConn({ connectionId: "slack-2", platform: "slack", displayName: "Beta" }),
        channelConn({ connectionId: "discord-1", platform: "discord", displayName: "Labs Server" }),
      ],
    });
    const host = await mount(
      createElement(ChannelsSettingsMain, {
        slackPort: slackPortMock({ kind: "unavailable" }),
        botChannelPort,
      }),
    );

    expect(host.querySelector('[data-channels-section="sidecars"]')).toBeNull();
    expect(host.querySelector('[data-channels-section="unified"]')).not.toBeNull();
    expect(host.querySelector('[data-channel-summary="slack"]')?.textContent).toBe("2 workspaces connected");
    expect(host.querySelector('[data-channel-summary="discord"]')?.textContent).toBe("1 server connected");
    expect(host.querySelector('[data-channel-summary="telegram"]')?.textContent).toBe("Not connected");
    expect(host.querySelector('[data-channel-open="slack"]')?.textContent).toBe("Manage");
    expect(host.querySelector('[data-channel-open="discord"]')?.textContent).toBe("Manage");
    expect(host.querySelector('[data-channel-open="telegram"]')?.textContent).toBe("Connect");

    // Open Discord detail page
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="discord"]')?.click());
    expect(host.querySelector('[data-settings-page="discord"]')).not.toBeNull();
    await act(async () => host.querySelector<HTMLButtonElement>("[data-channels-back]")?.click());

    // Open Telegram detail page
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="telegram"]')?.click());
    expect(host.querySelector('[data-settings-page="telegram"]')).not.toBeNull();
    await act(async () => host.querySelector<HTMLButtonElement>("[data-channels-back]")?.click());

    // Open Slack detail page: 1-Click OAuth multi-workspace panel + progressive BYOB disclosure
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    expect(host.querySelector('[data-slack-workspaces-panel]')).not.toBeNull();
    expect(host.querySelectorAll('[data-channel-connection]')).toHaveLength(2);
    expect(host.querySelector('[data-channel-disclosure="slack-byob"]')).not.toBeNull();
  });

  it("shows each scope report on the corresponding unified Slack connection", async () => {
    setWebLocaleForTest("en");
    const reports = [undefined, { granted: [], missingRequired: ["chat:write"], missingFeature: [] }, { granted: [], missingRequired: [], missingFeature: ["users:read"] }, { granted: [], missingRequired: [], missingFeature: [] }];
    const connections = reports.map((scopeReport, index) => channelConn({ connectionId: `scope-${index}`, ...(scopeReport ? { scopeReport } : {}) }));
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort: slackPortMock({ kind: "unavailable" }), botChannelPort: botChannelPortMock({ kind: "ready", connections }) }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    for (const [index, state] of ["unknown", "missing", "missing", "complete"].entries()) {
      expect(host.querySelector(`[data-channel-connection="scope-${index}"] [data-slack-scope-state="${state}"]`)).not.toBeNull();
    }
    expect(host.querySelector('[data-channel-connection="scope-1"] [data-slack-scope-required]')).not.toBeNull();
    expect(host.querySelector('[data-channel-connection="scope-2"] [data-slack-scope-feature]')).not.toBeNull();
  });

  it("says plainly when the host cannot run Slack or unified channels", async () => {
    setWebLocaleForTest("en");
    const host = await mount(
      createElement(ChannelsSettingsMain, {
        slackPort: slackPortMock({ kind: "unavailable" }),
        botChannelPort: botChannelPortMock({ kind: "unavailable" }),
      }),
    );

    const slack = host.querySelector<HTMLElement>('[data-channel-card="slack"]');
    expect(slack?.textContent).toContain("Slack isn't available on this host.");
    expect(host.querySelector('[data-channel-open="slack"]')).toBeNull();
    expect(host.querySelector('[data-channel-card="telegram"]')?.textContent).toContain("Host connector not available yet");
    expect(host.querySelector('[data-channel-card="discord"]')).not.toBeNull();
    expect(host.querySelectorAll('button[role="switch"]')).toHaveLength(0);
  });

  it("opens the legacy Slack settings page wired to slackPort when botChannels is unavailable", async () => {
    setWebLocaleForTest("en");
    const slackPort = slackPortMock(
      { kind: "ready", config: config({ status: "reconnecting" }), linkedUsers: [] },
      { config: config({ status: "connected", authMode: "workspace" }), linkedUsers: [] },
    );
    const host = await mount(
      createElement(ChannelsSettingsMain, {
        slackPort,
        botChannelPort: botChannelPortMock({ kind: "unavailable" }),
      }),
    );

    const card = host.querySelector<HTMLElement>('[data-channel-card="slack"]');
    expect(card?.textContent).toContain("Reconnecting");
    const manage = host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]');
    expect(manage?.textContent).toBe("Manage");
    await act(async () => manage?.click());

    const page = host.querySelector<HTMLElement>('[data-settings-page="slack"]');
    expect(page).not.toBeNull();
    const workspace = host.querySelector<HTMLButtonElement>('button[data-auth-mode="workspace"]');
    await act(async () => workspace?.click());
    const save = host.querySelector<HTMLButtonElement>('button[aria-label="Save Slack settings"]');
    await act(async () => save?.click());
    expect(slackPort.save).toHaveBeenCalledTimes(1);
    expect(slackPort.save.mock.calls[0]?.[0]).toMatchObject({ connectionId: "slack-default", authMode: "workspace" });

    const back = host.querySelector<HTMLButtonElement>("[data-channels-back]");
    await act(async () => back?.click());
    expect(host.querySelector('[data-settings-page="slack"]')).toBeNull();
    expect(host.querySelector<HTMLElement>('[data-channel-card="slack"]')?.textContent).toContain("Connected");
  });

  it("fills the Slack page's channel picker from the host's list_channels", async () => {
    setWebLocaleForTest("en");
    const slackPort = slackPortMock({ kind: "ready", config: config(), linkedUsers: [] }, undefined, {
      kind: "listed",
      channels: [{ id: "C0ENGCORE01", name: "eng-core", isPrivate: false, isMember: true }],
    });
    const host = await mount(
      createElement(ChannelsSettingsMain, {
        slackPort,
        botChannelPort: botChannelPortMock({ kind: "unavailable" }),
      }),
    );
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    await act(async () => { await Promise.resolve(); });
    expect(slackPort.listChannels).toHaveBeenCalledWith("slack-default");
    await act(async () => host.querySelector<HTMLButtonElement>('button[data-channel-scope="listed"]')?.click());
    expect(host.querySelector('[data-slack-channel-picker="allowlist"] button[data-slack-channel-option="C0ENGCORE01"]')).not.toBeNull();
  });

  it("reloads the dedicated Slack snapshot when its unified workspace row is removed", async () => {
    setWebLocaleForTest("en");
    const configured = config({ connectionId: "slack-ws-1", teamId: "T7777777777", botUserId: "U7777777777", status: "disabled", enabled: false });
    const load = vi.fn()
      .mockResolvedValueOnce({ kind: "ready", config: configured, linkedUsers: [] })
      .mockResolvedValue({ kind: "ready", config: null, linkedUsers: [] });
    const slackPort = { ...slackPortMock({ kind: "ready", config: configured, linkedUsers: [] }), load };
    const host = await mount(
      createElement(ChannelsSettingsMain, {
        slackPort,
        botChannelPort: botChannelPortMock({
          kind: "ready",
          connections: [channelConn({ connectionId: "slack-ws-1", externalScopeId: "T7777777777" })],
        }),
      }),
    );
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    expect(host.querySelector<HTMLElement>('[data-slack-status-card]')?.textContent).toContain("T7777777777");
    expect(load).toHaveBeenCalledTimes(1);

    const card = host.querySelector<HTMLElement>('[data-channel-connection="slack-ws-1"]');
    expect(card).not.toBeNull();
    await act(async () => [...card!.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Remove")?.click());
    await act(async () => [...host.querySelectorAll<HTMLButtonElement>('[data-channel-remove-confirm="slack-ws-1"] button')].find((button) => button.textContent === "Remove connection")?.click());
    await act(async () => { await Promise.resolve(); });

    expect(load).toHaveBeenCalledTimes(2);
    expect(host.querySelector('[data-channel-connection="slack-ws-1"]')).toBeNull();
    expect(host.querySelector<HTMLElement>('[data-settings-page="slack"]')?.textContent).not.toContain("T7777777777");
  });

  it("rejects malformed Slack allowlist IDs in unified routing before adding", async () => {
    setWebLocaleForTest("en");
    const botChannelPort = botChannelPortMock({
      kind: "ready",
      connections: [channelConn({ connectionId: "slack-ws-1", channelScope: "listed" })],
    });
    const host = await mount(createElement(ChannelsSettingsMain, {
      slackPort: slackPortMock({ kind: "unavailable" }),
      botChannelPort,
    }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    const card = host.querySelector<HTMLElement>('[data-channel-connection="slack-ws-1"]');
    await act(async () => card?.querySelector<HTMLButtonElement>('[data-channel-action="routing"]')?.click());
    const panel = host.querySelector<HTMLElement>('[data-channel-routing-panel="slack-ws-1"]');
    const input = panel?.querySelector<HTMLInputElement>("input");
    expect(input).not.toBeNull();
    await act(async () => setInputValue(input!, "bad"));
    await act(async () => [...panel!.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Add")?.click());

    expect(input!.value).toBe("bad");
    expect(botChannelPort.updateRouting).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Use Slack channel IDs starting with C or G (invalid: BAD).");
  });

  it("rejects saving listed-only Slack routing with an empty allowlist", async () => {
    setWebLocaleForTest("en");
    const botChannelPort = botChannelPortMock({
      kind: "ready",
      connections: [channelConn({ connectionId: "slack-ws-1", channelScope: "all" })],
    });
    const host = await mount(createElement(ChannelsSettingsMain, {
      slackPort: slackPortMock({ kind: "unavailable" }),
      botChannelPort,
    }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    const card = host.querySelector<HTMLElement>('[data-channel-connection="slack-ws-1"]');
    await act(async () => card?.querySelector<HTMLButtonElement>('[data-channel-action="routing"]')?.click());
    const panel = host.querySelector<HTMLElement>('[data-channel-routing-panel="slack-ws-1"]');
    await act(async () => panel?.querySelector<HTMLButtonElement>('[data-scope-option="listed"]')?.click());
    await act(async () => panel?.querySelector<HTMLButtonElement>('[data-channel-save-routing]')?.click());

    expect(botChannelPort.updateRouting).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Add at least one allowed channel ID, or switch to all channels.");
  });

  it("rejects malformed Slack binding channel IDs in unified routing before adding", async () => {
    setWebLocaleForTest("en");
    const botChannelPort = botChannelPortMock({
      kind: "ready",
      connections: [channelConn({ connectionId: "slack-ws-1", channelScope: "listed" })],
    });
    const host = await mount(createElement(ChannelsSettingsMain, {
      slackPort: slackPortMock({ kind: "unavailable" }),
      botChannelPort,
      availableBots: [{ id: "goat", name: "GOAT" }],
    }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    const card = host.querySelector<HTMLElement>('[data-channel-connection="slack-ws-1"]');
    await act(async () => card?.querySelector<HTMLButtonElement>('[data-channel-action="routing"]')?.click());
    const panel = host.querySelector<HTMLElement>('[data-channel-routing-panel="slack-ws-1"]');
    const input = panel?.querySelector<HTMLInputElement>('[data-binding-scope-input]');
    expect(input).not.toBeNull();
    await act(async () => setInputValue(input!, "not-a-channel"));
    await act(async () => panel?.querySelector<HTMLButtonElement>('[data-binding-add]')?.click());

    expect(input!.value).toBe("not-a-channel");
    expect(botChannelPort.updateRouting).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Enter a valid Slack channel ID such as C0123456789.");
  });

  it("accepts a Slack direct-message binding ID in unified routing", async () => {
    setWebLocaleForTest("en");
    const botChannelPort = botChannelPortMock({
      kind: "ready",
      connections: [channelConn({ connectionId: "slack-ws-1", channelScope: "all" })],
    });
    const host = await mount(createElement(ChannelsSettingsMain, {
      slackPort: slackPortMock({ kind: "unavailable" }),
      botChannelPort,
      availableBots: [{ id: "goat", name: "GOAT" }],
    }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    const card = host.querySelector<HTMLElement>('[data-channel-connection="slack-ws-1"]');
    await act(async () => card?.querySelector<HTMLButtonElement>('[data-channel-action="routing"]')?.click());
    const panel = host.querySelector<HTMLElement>('[data-channel-routing-panel="slack-ws-1"]');
    const input = panel?.querySelector<HTMLInputElement>('[data-binding-scope-input]');
    await act(async () => setInputValue(input!, "d0123456789"));
    await act(async () => panel?.querySelector<HTMLButtonElement>('[data-binding-add]')?.click());
    expect(panel?.querySelector('[data-channel-binding-row="D0123456789"]')).not.toBeNull();
    await act(async () => panel?.querySelector<HTMLButtonElement>('[data-channel-save-routing]')?.click());

    expect(botChannelPort.updateRouting).toHaveBeenCalledWith(expect.objectContaining({
      botBindings: [{ scopeId: "D0123456789", botId: "goat" }],
    }));
  });

  it("still saves a canonicalizable valid Slack channel ID in unified routing", async () => {
    setWebLocaleForTest("en");
    const botChannelPort = botChannelPortMock({
      kind: "ready",
      connections: [channelConn({ connectionId: "slack-ws-1", channelScope: "listed" })],
    });
    const host = await mount(createElement(ChannelsSettingsMain, {
      slackPort: slackPortMock({ kind: "unavailable" }),
      botChannelPort,
    }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    const card = host.querySelector<HTMLElement>('[data-channel-connection="slack-ws-1"]');
    await act(async () => card?.querySelector<HTMLButtonElement>('[data-channel-action="routing"]')?.click());
    const panel = host.querySelector<HTMLElement>('[data-channel-routing-panel="slack-ws-1"]');
    const input = panel?.querySelector<HTMLInputElement>("input");
    await act(async () => setInputValue(input!, "c0123456789"));
    await act(async () => [...panel!.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Add")?.click());
    await act(async () => panel?.querySelector<HTMLButtonElement>('[data-channel-save-routing]')?.click());

    expect(botChannelPort.updateRouting).toHaveBeenCalledTimes(1);
    expect(botChannelPort.updateRouting).toHaveBeenCalledWith(expect.objectContaining({ allowedScopeIds: ["C0123456789"] }));
  });

  it("does not let existing malformed Slack routing rows block a scope change", async () => {
    setWebLocaleForTest("en");
    const existing = channelConn({
      connectionId: "slack-ws-1",
      channelScope: "listed",
      allowedScopeIds: ["bad"],
      botBindings: [{ scopeId: "D0123456789", botId: "goat" }],
    });
    const botChannelPort = botChannelPortMock({
      kind: "ready",
      connections: [existing],
    });
    const host = await mount(createElement(ChannelsSettingsMain, {
      slackPort: slackPortMock({ kind: "unavailable" }),
      botChannelPort,
    }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    const card = host.querySelector<HTMLElement>('[data-channel-connection="slack-ws-1"]');
    await act(async () => card?.querySelector<HTMLButtonElement>('[data-channel-action="routing"]')?.click());
    const panel = host.querySelector<HTMLElement>('[data-channel-routing-panel="slack-ws-1"]');
    await act(async () => panel?.querySelector<HTMLButtonElement>('[data-scope-option="all"]')?.click());
    await act(async () => panel?.querySelector<HTMLButtonElement>('[data-channel-save-routing]')?.click());

    expect(botChannelPort.updateRouting).toHaveBeenCalledTimes(1);
    expect(botChannelPort.updateRouting).toHaveBeenCalledWith(expect.objectContaining({
      channelScope: "all",
      allowedScopeIds: ["bad"],
      botBindings: [{ scopeId: "D0123456789", botId: "goat" }],
    }));
  });

  it("reloads the dedicated Slack snapshot when a unified workspace linked user is unlinked", async () => {
    setWebLocaleForTest("en");
    const configured = config({ connectionId: "slack-ws-1", teamId: "T7777777777", botUserId: "U7777777777", status: "disabled", enabled: false });
    const linked = { slackUserId: "U_LINKED_A", teamId: "T7777777777", goatAccountId: "acct-dummy", linkedAt: "2026-12-12T10:00:00Z" };
    const load = vi.fn()
      .mockResolvedValueOnce({ kind: "ready", config: configured, linkedUsers: [linked] })
      .mockResolvedValue({ kind: "ready", config: configured, linkedUsers: [] });
    const slackPort = { ...slackPortMock({ kind: "ready", config: configured, linkedUsers: [linked] }), load };
    const baseBotPort = botChannelPortMock({
      kind: "ready",
      connections: [channelConn({ connectionId: "slack-ws-1", externalScopeId: "T7777777777" })],
    });
    const botChannelPort = {
      ...baseBotPort,
      getConnection: vi.fn(async () => ({
        connection: channelConn({ connectionId: "slack-ws-1", externalScopeId: "T7777777777" }),
        linkedUsers: [{ externalUserId: "U_LINKED_A", goatAccountId: "acct-dummy", linkedAt: "2026-12-12T10:00:00Z" }],
      })),
    };
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort, botChannelPort }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    expect(load).toHaveBeenCalledTimes(1);

    const card = host.querySelector<HTMLElement>('[data-channel-connection="slack-ws-1"]');
    await act(async () => card?.querySelector<HTMLButtonElement>('[data-channel-action="routing"]')?.click());
    await act(async () => { await Promise.resolve(); });
    expect(host.querySelector('[data-linked-channel-user="U_LINKED_A"]')).not.toBeNull();
    await act(async () => host.querySelector<HTMLButtonElement>('[data-linked-channel-user="U_LINKED_A"] button')?.click());
    await act(async () => { await Promise.resolve(); });

    expect(load).toHaveBeenCalledTimes(2);
    expect(host.querySelector('[data-linked-channel-user="U_LINKED_A"]')).toBeNull();
  });

  it("renders Korean localized copy for unified channels and Connect CTA", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const host = await mount(
      createElement(ChannelsSettingsMain, {
        slackPort: slackPortMock({ kind: "ready", config: null, linkedUsers: [] }),
        botChannelPort: botChannelPortMock({ kind: "ready", connections: [] }),
      }),
    );
    expect(host.querySelector('[data-channel-open="slack"]')?.textContent).toBe("연결");
    expect(host.querySelector('[data-channel-open="discord"]')?.textContent).toBe("연결");
    expect(host.querySelector('[data-channel-open="telegram"]')?.textContent).toBe("연결");
    expect(host.querySelector('[data-channel-card="slack"]')?.textContent).toContain("연결 안 됨");
  });

  it("asks for the manual Slack handoff on Hosted Web, omits callbackOrigin on Desktop and keeps loopback origins (#5552)", async () => {
    setWebLocaleForTest("en");
    const origLocation = window.location;
    try {
      for (const [origin, expected] of [
        ["null", undefined],
        ["app://-", undefined],
        ["https://nightly.app.trygoat.ai", "manual"],
        ["http://127.0.0.1:3875", "http://127.0.0.1:3875"],
      ] as const) {
        Object.defineProperty(window, "location", { configurable: true, value: { origin } });
        const botChannelPort = botChannelPortMock({ kind: "ready", connections: [] });
        const host = await mount(
          createElement(ChannelsSettingsMain, {
            slackPort: slackPortMock({ kind: "ready", config: null, linkedUsers: [] }),
            botChannelPort,
          }),
        );
        await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
        await act(async () => host.querySelector<HTMLButtonElement>('[data-slack-connect-oauth]')?.click());
        expect(botChannelPort.startOAuth).toHaveBeenCalledWith({
          platform: "slack",
          ...(expected ? { callbackOrigin: expected } : {}),
          clientSurface: "web",
        });
        if (expected === "manual") {
          // The bridge's manual page shows a one-time code; pasting it here finishes on the host that started it.
          const input = host.querySelector<HTMLInputElement>("[data-oauth-handoff-input]");
          expect(input).not.toBeNull();
          await act(async () => {
            Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "HANDOFF-HOSTED");
            input!.dispatchEvent(new Event("input", { bubbles: true }));
          });
          await act(async () => host.querySelector<HTMLButtonElement>("[data-oauth-handoff-submit]")?.click());
          expect(botChannelPort.completeOAuth).toHaveBeenCalledWith({ platform: "slack", state: "st1", handoffCode: "HANDOFF-HOSTED" });
        }
        cleanup?.();
        cleanup = null;
      }
    } finally {
      Object.defineProperty(window, "location", { configurable: true, value: origLocation });
    }
  });

  it("normalizes Slack case variants before adding duplicate routing entries", async () => {
    setWebLocaleForTest("en");
    const connection = channelConn({
      connectionId: "slack-routing-case",
      platform: "slack",
      channelScope: "listed",
      allowedScopeIds: ["c0123456789"],
      botBindings: [{ scopeId: "c0123456789", botId: "goat" }],
    });
    const botChannelPort = botChannelPortMock({ kind: "ready", connections: [connection] });
    const host = await mount(
      createElement(ChannelsSettingsMain, {
        slackPort: slackPortMock({ kind: "unavailable" }),
        botChannelPort,
        availableBots: [{ id: "goat", name: "GOAT" }],
      }),
    );
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-action="routing"]')?.click());

    const setInput = async (selector: string, value: string) => {
      const input = host.querySelector<HTMLInputElement>(selector);
      expect(input).not.toBeNull();
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
        input!.dispatchEvent(new Event("input", { bubbles: true }));
      });
    };

    await setInput("[data-binding-scope-input]", "c0123456789");
    await act(async () => host.querySelector<HTMLButtonElement>("[data-binding-add]")?.click());
    expect(host.querySelectorAll("[data-channel-binding-row]")).toHaveLength(1);
    expect(host.querySelector<HTMLElement>("[data-channel-bindings-editor]")?.textContent).toContain("That ID is already bound.");

    const allowedInput = host.querySelector<HTMLInputElement>('[data-channel-routing-panel="slack-routing-case"] input[placeholder="Channel or chat ID"]');
    expect(allowedInput).not.toBeNull();
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(allowedInput, "c0123456789");
      allowedInput!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const addAllowed = [...host.querySelectorAll<HTMLButtonElement>('[data-channel-routing-panel="slack-routing-case"] button')]
      .find((button) => button.textContent === "Add");
    await act(async () => addAllowed?.click());
    expect(host.querySelector<HTMLElement>('[data-channel-routing-panel="slack-routing-case"]')?.textContent).not.toContain("C0123456789");
  });

  it("removes only the selected bot when legacy Slack rows share a channel ID", async () => {
    setWebLocaleForTest("en");
    const connection = channelConn({
      connectionId: "slack-routing-legacy-conflict",
      platform: "slack",
      channelScope: "listed",
      botBindings: [
        { scopeId: "C0123456789", botId: "bot-a" },
        { scopeId: "C0123456789", botId: "bot-b" },
      ],
    });
    const botChannelPort = botChannelPortMock({ kind: "ready", connections: [connection] });
    const host = await mount(
      createElement(ChannelsSettingsMain, {
        slackPort: slackPortMock({ kind: "unavailable" }),
        botChannelPort,
        availableBots: [
          { id: "bot-a", name: "Alpha" },
          { id: "bot-b", name: "Beta" },
        ],
      }),
    );
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-action="routing"]')?.click());

    expect(host.querySelectorAll("[data-channel-binding-row]")).toHaveLength(2);
    const firstRemove = host.querySelector<HTMLButtonElement>("[data-channel-binding-row] button");
    await act(async () => firstRemove?.click());
    expect(host.querySelectorAll("[data-channel-binding-row]")).toHaveLength(1);
    const rowText = host.querySelector<HTMLElement>("[data-channel-binding-row]")?.textContent;
    expect(rowText).not.toContain("Alpha");
    expect(rowText).toContain("Beta");
  });
});
