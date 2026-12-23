// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChannelConnectionConfig, SidecarSlotInput, SidecarSlotView } from "@goat2/client/bot-channels";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import type { BotChannelHostPort, BotChannelHostState } from "./botChannelHostAdapter.ts";
import { SlackWorkspacesPanel } from "./SlackWorkspacesPanel.tsx";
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
    saveSearchToken: vi.fn(async () => after),
    saveUserToken: vi.fn(async () => after),
  };
}

function sidecarFromInput(slot: SidecarSlotInput): SidecarSlotView {
  const hasBearerToken = (slot.bearerToken ?? "").trim().length > 0;
  const backpressurePolicy = slot.backpressurePolicy ?? "drop_newest";
  return {
    settings: {
      slotId: slot.slotId,
      displayName: slot.displayName,
      baseUrl: slot.baseUrl,
      enabled: slot.enabled,
      effectiveRuntimeMode: slot.effectiveRuntimeMode ?? "approval-required",
      allowedSenderIds: [...(slot.allowedSenderIds ?? [])],
      openDm: slot.openDm ?? false,
      allowAttachments: slot.allowAttachments ?? false,
      backpressurePolicy,
      hasBearerToken,
    },
    pendingInbound: 0,
    summary: {
      id: slot.slotId,
      displayName: slot.displayName,
      baseUrl: slot.baseUrl,
      state: "healthy",
      healthy: true,
      backpressurePolicy,
      consecutiveFailures: 0,
      reconnectCount: 0,
      eventsReceived: 0,
      eventsDropped: 0,
    },
  };
}

function sidecarById(slots: readonly SidecarSlotView[], slotId: string): SidecarSlotView {
  const found = slots.find((slot) => slot.settings.slotId === slotId);
  if (!found) throw new Error("Sidecar slot not found.");
  return found;
}

function botChannelPortMock(
  state: BotChannelHostState,
  sidecars?: { readonly serve?: boolean; readonly slots?: readonly SidecarSlotView[] },
): BotChannelHostPort {
  const slots = sidecars?.slots ?? [];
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
    sidecarsAvailable: vi.fn(async () => sidecars?.serve === true),
    listSidecarSlots: vi.fn(async () => [...slots]),
    upsertSidecarSlot: vi.fn(async (slot: SidecarSlotInput) => sidecarFromInput(slot)),
    reconnectSidecarSlot: vi.fn(async (slotId: string) => sidecarById(slots, slotId)),
    stopAndRestartSidecarSlot: vi.fn(async (slotId: string) => sidecarById(slots, slotId)),
    removeSidecarSlot: vi.fn(async (slotId: string) => ({ connectionId: slotId })),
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

  it.each(["oauthManaged", "byob"] as const)("shows and saves Slack agent tools only for the selected %s workspace", async (mode) => {
    setWebLocaleForTest("en");
    const managed = {
      ...channelConn({ connectionId: "slack-ws-acme" }),
      displayName: "Acme Engineering", externalScopeId: "T01ACMEENG", botHandle: "@goat-acme",
      slackToolOptIns: { members: true, history: false, historyChannelIds: [], search: false },
    };
    const byob = {
      ...channelConn({ connectionId: "slack-ws-studio", mode: "byob", authMode: "workspace", hasAppToken: true, hasUserToken: true }),
      displayName: "Studio Research", externalScopeId: "T02STUDIO01", botHandle: "@studio-bot",
      slackToolOptIns: { members: false, history: true, historyChannelIds: ["C02STUDIO01"], search: true },
    };
    const selected = mode === "oauthManaged" ? managed : byob;
    const other = mode === "oauthManaged" ? byob : managed;
    const botChannelPort = botChannelPortMock({ kind: "ready", connections: [managed, byob] });
    const slackPort = slackPortMock({ kind: "ready", config: null, linkedUsers: [] });
    vi.mocked(slackPort.saveToolOptIns).mockImplementation(async (connectionId, toolOptIns) => ({
      config: config({
        connectionId, teamId: selected.externalScopeId, hasAppToken: selected.hasAppToken,
        hasUserToken: selected.hasUserToken, authMode: selected.authMode, toolOptIns,
      }),
      linkedUsers: [],
    }));
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort, botChannelPort }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    const card = (id: string) => host.querySelector<HTMLElement>(`[data-channel-connection="${id}"]`);
    const toggle = (id: string, name: string) =>
      card(id)?.querySelector<HTMLButtonElement>(`[role="switch"][aria-label="${name}"]`);
    const save = (id: string) => card(id)?.querySelector<HTMLButtonElement>('button[aria-label="Save Slack agent tools"]');
    const id = selected.connectionId;
    const row = card(id);
    expect(row?.textContent).toContain(selected.displayName);
    expect(row?.textContent).toContain(selected.externalScopeId);
    expect(row?.textContent).toContain(selected.botHandle);
    expect(row?.textContent).toContain(mode === "oauthManaged" ? "OAuth" : "BYOB");
    expect.soft(row?.textContent).toContain(mode === "oauthManaged" ? "Linked accounts only" : "Workspace members");
    const initial = selected.slackToolOptIns;
    for (const [name, enabled] of [["Member lookup", initial.members], ["Channel history", initial.history], ["Search", initial.search]] as const) {
      expect.soft(toggle(id, name)?.getAttribute("aria-checked"), `${mode} ${name}`).toBe(String(enabled));
    }
    if (initial.history) expect(row?.querySelector('[data-slack-history-channel="C02STUDIO01"]')).toBeTruthy();
    expect(save(id)?.disabled).toBe(true);
    await act(async () => toggle(id, "Member lookup")?.click());
    expect(save(id)?.disabled).toBe(false);
    expect(save(other.connectionId)?.disabled).toBe(true);
    await act(async () => save(id)?.click());
    expect(slackPort.saveToolOptIns).toHaveBeenCalledTimes(1);
    expect(slackPort.saveToolOptIns).toHaveBeenCalledWith(id, { ...initial, members: !initial.members }, selected.externalScopeId, initial);
    expect(toggle(id, "Member lookup")?.getAttribute("aria-checked")).toBe(String(!initial.members));
    expect(save(id)?.disabled).toBe(true);
    expect(toggle(other.connectionId, "Member lookup")?.getAttribute("aria-checked")).toBe(String(other.slackToolOptIns.members));
    expect(slackPort.save).not.toHaveBeenCalled();
    expect(slackPort.saveUserToken).not.toHaveBeenCalled();
    expect(botChannelPort.configureByob).not.toHaveBeenCalled();
  });

  it.each(["oauthManaged", "byob"] as const)("writes and clears a %s search token without losing the tool draft", async (mode) => {
    setWebLocaleForTest("en");
    const connectionId = "slack-ws-1";
    const teamId = "T01ACME";
    const toolOptIns = { members: false, history: false, historyChannelIds: [], search: false };
    const workspace = channelConn({
      connectionId, externalScopeId: teamId, mode, slackToolOptIns: toolOptIns,
      channelScope: "listed", allowedScopeIds: ["C01ROUTING"],
      scopeReport: { granted: [], missingRequired: [], missingFeature: ["users:read"] },
    });
    const botChannelPort = botChannelPortMock({ kind: "ready", connections: [workspace] });
    const slackPort = slackPortMock({ kind: "ready", config: config({ connectionId, teamId, toolOptIns }), linkedUsers: [] });
    vi.mocked(slackPort.saveSearchToken).mockImplementation(async (_id, _team, token) => ({
      config: config({ connectionId, teamId, toolOptIns, hasUserToken: token !== null }), linkedUsers: [],
    }));
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort, botChannelPort }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    expect(host.querySelectorAll("[data-slack-tool-opt-ins]")).toHaveLength(1);
    const card = host.querySelector<HTMLElement>("[data-channel-connection]")!;
    expect(card.textContent).toContain("C01ROUTING");
    expect(card.textContent).toContain("users:read");
    expect(card.textContent).toContain(mode === "oauthManaged" ? "Re-authorize this workspace" : "reinstall");
    const button = (name: string) => [...card.querySelectorAll("button")].find((b) => b.textContent === name)!;
    const search = card.querySelector<HTMLButtonElement>('[role="switch"][aria-label="Search"]')!;
    await act(async () => search.click());
    expect(card.textContent).toContain("search:read");
    const field = card.querySelector<HTMLInputElement>('[data-slack-search-token] input[type=password]')!;
    const token = ["xoxp", "1", "2", "test"].join("-");
    await act(async () => setInputValue(field, token));
    await act(async () => button("Save token").click());
    expect(slackPort.saveSearchToken).toHaveBeenCalledWith(connectionId, teamId, token);
    expect(field.value).toBe("");
    expect(search.getAttribute("aria-checked")).toBe("true");
    expect(button("Save tools").disabled).toBe(false);
    await act(async () => button("Remove token").click());
    expect(slackPort.saveSearchToken).toHaveBeenLastCalledWith(connectionId, teamId, null);
    expect(card.textContent).toContain("search:read");
    expect(slackPort.saveToolOptIns).not.toHaveBeenCalled();
    expect(slackPort.save).not.toHaveBeenCalled();
    expect(slackPort.saveUserToken).not.toHaveBeenCalled();
    expect(botChannelPort.configureByob).not.toHaveBeenCalled();
    expect(botChannelPort.reconnect).not.toHaveBeenCalled();
  });

  it("keeps drafts on rejected or mismatched Slack responses and redacts token errors", async () => {
    const toolOptIns = { members: false, history: false, historyChannelIds: [], search: true };
    const workspace = channelConn({ slackToolOptIns: toolOptIns });
    const slackPort = slackPortMock({ kind: "ready", config: null, linkedUsers: [] });
    const token = ["xoxp", "1", "2", "test"].join("-");
    vi.mocked(slackPort.saveSearchToken).mockRejectedValueOnce(new Error("Rejected " + token));
    vi.mocked(slackPort.saveToolOptIns).mockResolvedValueOnce({
      config: config({ connectionId: workspace.connectionId, teamId: "TOTHER", toolOptIns: { ...toolOptIns, members: true } }),
      linkedUsers: [],
    });
    const host = await mount(createElement(ChannelsSettingsMain, {
      slackPort, botChannelPort: botChannelPortMock({ kind: "ready", connections: [workspace] }),
    }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    const tools = host.querySelector<HTMLElement>("[data-slack-tool-opt-ins]")!;
    await act(async () => tools.querySelector<HTMLButtonElement>('[aria-label="Member lookup"]')!.click());
    const save = tools.querySelector<HTMLButtonElement>('[aria-label="Save Slack agent tools"]')!;
    await act(async () => save.click());
    expect(tools.querySelector("[role=alert]")?.textContent).toContain("unexpected");
    expect(save.disabled).toBe(false);
    const field = tools.querySelector<HTMLInputElement>('input[type=password]')!;
    await act(async () => setInputValue(field, token));
    await act(async () => tools.querySelector<HTMLButtonElement>("[data-slack-search-token] button")!.click());
    expect(tools.querySelector("[role=alert]")?.textContent).toContain("Rejected");
    expect(tools.textContent).not.toContain(token);
    expect(field.value).toBe(token);
  });

  it("discards an in-flight save and token input when another team replaces the same connection ID", async () => {
    const toolOptIns = { members: false, history: false, historyChannelIds: [], search: true };
    const workspace = channelConn({ slackToolOptIns: toolOptIns });
    const port = botChannelPortMock({ kind: "ready", connections: [workspace] });
    const toolsPort = slackPortMock({ kind: "ready", config: null, linkedUsers: [] });
    let finish!: (result: SlackHostSnapshot) => void;
    vi.mocked(toolsPort.saveToolOptIns).mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    const onUpsertWorkspace = vi.fn();
    const root = createRoot(document.body.appendChild(document.createElement("div")));
    cleanup = () => act(() => root.unmount());
    const render = (externalScopeId: string) => root.render(createElement(SlackWorkspacesPanel, {
      port, toolsPort, workspaces: [{ ...workspace, externalScopeId }], onUpsertWorkspace,
      onRemoveWorkspace: vi.fn(), onReloadWorkspaces: vi.fn(),
    }));
    await act(async () => render("T01ACME"));
    const members = () => document.querySelector<HTMLButtonElement>('[role="switch"][aria-label="Member lookup"]')!;
    await act(async () => members().click());
    await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="Save Slack agent tools"]')!.click());
    expect(members().disabled).toBe(true);
    await act(async () => render("T02STUDIO"));
    await act(async () => finish({
      config: config({ connectionId: workspace.connectionId, teamId: "T01ACME", toolOptIns: { ...toolOptIns, members: true } }),
      linkedUsers: [],
    }));
    expect(onUpsertWorkspace).not.toHaveBeenCalled();
    expect(members().getAttribute("aria-checked")).toBe("false");
    expect(members().disabled).toBe(false);
    await act(async () => setInputValue(document.querySelector<HTMLInputElement>('input[type=password]')!, ["xoxp", "test"].join("-")));
    await act(async () => render("T03DEMO"));
    expect(document.querySelector<HTMLInputElement>('input[type=password]')?.value).toBe("");
    await act(async () => render(""));
    expect(document.querySelector("[data-slack-tool-opt-ins]")).toBeNull();
    expect(document.body.textContent).toContain("Reconnect to verify");
  });

  it("keeps one legacy editor when an older unified card has no opt-in field", async () => {
    const workspace = channelConn({ mode: "byob", hasAppToken: true });
    const host = await mount(createElement(ChannelsSettingsMain, {
      slackPort: slackPortMock({ kind: "ready", config: config({ connectionId: workspace.connectionId }), linkedUsers: [] }),
      botChannelPort: botChannelPortMock({ kind: "ready", connections: [workspace] }),
    }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-open="slack"]')?.click());
    expect(host.querySelector("[data-channel-connection] [data-slack-tool-opt-ins]")).toBeNull();
    expect(host.querySelectorAll("[data-slack-tool-opt-ins]")).toHaveLength(1);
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
    expect(botChannelPort.unlinkUser).not.toHaveBeenCalled();
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-unlink-confirm="U_LINKED_A"] [data-danger-button]')?.click());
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

  function failedSlot(): SidecarSlotView {
    return {
      settings: {
        slotId: "local-bot", displayName: "Local bot", baseUrl: "http://127.0.0.1:8787", enabled: true,
        effectiveRuntimeMode: "approval-required", allowedSenderIds: [], openDm: true, allowAttachments: false,
        backpressurePolicy: "drop_newest", hasBearerToken: false,
      },
      pendingInbound: 2,
      summary: {
        id: "local-bot", displayName: "Local bot", baseUrl: "http://127.0.0.1:8787", state: "failed", healthy: false,
        backpressurePolicy: "drop_newest", consecutiveFailures: 1, reconnectCount: 0, eventsReceived: 0, eventsDropped: 0,
      },
      lastReceipt: { requestId: "req_1", state: "failed", updatedAtMs: 0 },
    };
  }

  it("lists sidecar slots from the host and keeps security exceptions on the summary line", async () => {
    setWebLocaleForTest("en");
    const botChannelPort = botChannelPortMock({ kind: "ready", connections: [] }, { serve: true, slots: [failedSlot()] });
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort: slackPortMock({ kind: "unavailable" }), botChannelPort }));
    const line = host.querySelector("[data-sidecar-summary-line]");
    expect(host.querySelector('[data-channels-section="sidecars"]')).not.toBeNull();
    expect(line?.textContent).toContain("Local bot");
    expect(line?.textContent).toContain("Failed");
    expect(line?.textContent).toContain("Open DM on");
    expect(line?.textContent).toContain("Token missing");
    expect(line?.textContent).not.toContain("127.0.0.1");
    expect(host.querySelector("[data-sidecar-details]")?.textContent).toContain("http://127.0.0.1:8787");
  });

  it("flags Open DM on the summary line only while no sender is listed", async () => {
    setWebLocaleForTest("en");
    const listed = failedSlot();
    const slot: SidecarSlotView = { ...listed, settings: { ...listed.settings, allowedSenderIds: ["alice"] } };
    const botChannelPort = botChannelPortMock({ kind: "ready", connections: [] }, { serve: true, slots: [slot] });
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort: slackPortMock({ kind: "unavailable" }), botChannelPort }));
    const line = host.querySelector("[data-sidecar-summary-line]");
    expect(line?.textContent).toContain("Local bot");
    expect(line?.querySelector('[data-sidecar-security="open-dm"]')).toBeNull();
  });

  it("shows the host's owner alert for a slot under its summary line", async () => {
    setWebLocaleForTest("en");
    const slot: SidecarSlotView = { ...failedSlot(), ownerAlert: "The sidecar refused the bearer token (HTTP 401). Replies are held until the token is updated." };
    const botChannelPort = botChannelPortMock({ kind: "ready", connections: [] }, { serve: true, slots: [slot] });
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort: slackPortMock({ kind: "unavailable" }), botChannelPort }));
    const alert = host.querySelector('[data-sidecar-owner-alert][role="alert"]');
    expect(alert?.textContent).toContain("refused the bearer token (HTTP 401)");
    expect(host.querySelector("[data-sidecar-summary-line] [data-sidecar-owner-alert]")).toBeNull();
  });

  it("renders no owner alert line when the host reports none", async () => {
    setWebLocaleForTest("en");
    const botChannelPort = botChannelPortMock({ kind: "ready", connections: [] }, { serve: true, slots: [failedSlot()] });
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort: slackPortMock({ kind: "unavailable" }), botChannelPort }));
    expect(host.querySelector("[data-sidecar-summary-line]")?.textContent).toContain("Local bot");
    expect(host.querySelector("[data-sidecar-owner-alert]")).toBeNull();
  });

  it("sends the bearer token on upsert, shows the open-DM warning, and never renders the token back", async () => {
    setWebLocaleForTest("en");
    const token = "sidecar-secret-token";
    const botChannelPort = botChannelPortMock({ kind: "ready", connections: [] }, { serve: true, slots: [] });
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort: slackPortMock({ kind: "unavailable" }), botChannelPort }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-sidecar-action="add"]')?.click());
    const field = (name: string) => host.querySelector<HTMLInputElement>(`[data-sidecar-field="${name}"]`);
    setInputValue(field("slot-id") as HTMLInputElement, "desk");
    setInputValue(field("display-name") as HTMLInputElement, "Desk");
    setInputValue(field("base-url") as HTMLInputElement, "http://127.0.0.1:8787");
    setInputValue(field("bearer-token") as HTMLInputElement, token);
    await act(async () => host.querySelector<HTMLButtonElement>('[data-sidecar-field="open-dm"] button')?.click());
    expect(host.querySelector("[data-sidecar-open-dm-warning]")?.textContent).toContain("accepts every sender");
    // With senders listed, Open DM admits only them: no "every sender" warning.
    await act(async () => setInputValue(field("allowed-senders") as HTMLInputElement, "alice, bob"));
    expect(host.querySelector("[data-sidecar-open-dm-warning]")).toBeNull();
    expect(host.querySelector("[data-sidecar-open-dm-limited]")?.textContent).toContain("Only the listed senders");
    await act(async () => setInputValue(field("allowed-senders") as HTMLInputElement, " , "));
    expect(host.querySelector("[data-sidecar-open-dm-warning]")?.textContent).toContain("accepts every sender");
    expect(host.querySelector("[data-sidecar-open-dm-limited]")).toBeNull();
    await act(async () => host.querySelector<HTMLButtonElement>('[data-sidecar-action="save"]')?.click());
    expect(botChannelPort.upsertSidecarSlot).toHaveBeenCalledWith(expect.objectContaining({
      slotId: "desk", bearerToken: token, openDm: true, allowAttachments: false, baseUrl: "http://127.0.0.1:8787",
    }));
    expect(host.textContent).not.toContain(token);
    expect(host.querySelector('[data-sidecar-field="bearer-token"]')).toBeNull();
  });

  it("sends reconnect, stop-and-restart, and remove for a sidecar slot", async () => {
    setWebLocaleForTest("en");
    const slot = failedSlot();
    const botChannelPort = botChannelPortMock({ kind: "ready", connections: [] }, { serve: true, slots: [slot] });
    const host = await mount(createElement(ChannelsSettingsMain, { slackPort: slackPortMock({ kind: "unavailable" }), botChannelPort }));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-sidecar-action="reconnect"]')?.click());
    expect(botChannelPort.reconnectSidecarSlot).toHaveBeenCalledWith("local-bot");
    await act(async () => host.querySelector<HTMLButtonElement>('[data-sidecar-action="stop-restart"]')?.click());
    expect(host.querySelector('[data-sidecar-confirm-copy="stop-restart"]')?.textContent).toContain("shut down");
    await act(async () => host.querySelector<HTMLButtonElement>('[data-sidecar-confirm="stop-restart"]')?.click());
    expect(botChannelPort.stopAndRestartSidecarSlot).toHaveBeenCalledWith("local-bot");
    await act(async () => host.querySelector<HTMLButtonElement>('[data-sidecar-action="remove"]')?.click());
    expect(host.querySelector('[data-sidecar-confirm-copy="remove"]')).not.toBeNull();
    await act(async () => host.querySelector<HTMLButtonElement>('[data-sidecar-confirm="remove"]')?.click());
    expect(botChannelPort.removeSidecarSlot).toHaveBeenCalledWith("local-bot");
    expect(host.querySelector('[data-sidecar-slot="local-bot"]')).toBeNull();
  });
});
