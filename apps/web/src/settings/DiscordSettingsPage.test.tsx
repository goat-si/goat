// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChannelConnectionConfig } from "@goat2/client/bot-channels";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { resolveWebOAuthCallbackOrigin, type BotChannelHostPort } from "./botChannelHostAdapter.ts";
import { DiscordSettingsPage, buildDiscordInviteUrl } from "./DiscordSettingsPage.tsx";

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

function setInputValue(input: HTMLInputElement, value: string): void {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  descriptor?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
}

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function discordConn(overrides: Partial<ChannelConnectionConfig> = {}): ChannelConnectionConfig {
  return {
    connectionId: "discord-srv-1",
    platform: "discord",
    mode: "oauthManaged",
    enabled: true,
    status: "connected",
    displayName: "GOAT Labs Server",
    externalScopeId: "118293847561029384",
    botHandle: "GOAT#0001",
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
    attachmentCapability: { inboundDirect: true, outboundDirect: false },
    ...overrides,
  };
}

function makePort(overrides: Partial<BotChannelHostPort> = {}): BotChannelHostPort {
  return {
    sidecarsAvailable: vi.fn(async () => false),
    listSidecarSlots: vi.fn(async () => []),
    upsertSidecarSlot: vi.fn(async () => Promise.reject(new Error("sidecar slots are not used here"))),
    reconnectSidecarSlot: vi.fn(async () => Promise.reject(new Error("sidecar slots are not used here"))),
    stopAndRestartSidecarSlot: vi.fn(async () => Promise.reject(new Error("sidecar slots are not used here"))),
    removeSidecarSlot: vi.fn(async () => Promise.reject(new Error("sidecar slots are not used here"))),
    load: vi.fn(async () => ({ kind: "ready" as const, connections: [] })),
    listConnections: vi.fn(async () => []),
    getConnection: vi.fn(async () => ({
      connection: discordConn(),
      linkedUsers: [{ externalUserId: "998877", goatAccountId: "acct_1", linkedAt: "2026-12-10T09:00:00Z", displayName: "jun.dev" }],
    })),
    startOAuth: vi.fn(async () => ({
      authorizeUrl: "https://auth.trygoat.ai/channels/discord/authorize?state=st_disc_1",
      state: "st_disc_1",
      expiresAtMs: Date.now() + 300_000,
      manualHandoffSupported: true,
    })),
    completeOAuth: vi.fn(async () => ({
      connection: discordConn({ connectionId: "discord-srv-2", displayName: "Ops Guild" }),
      linkedUsers: [],
    })),
    configureByob: vi.fn(async () => ({
      connection: discordConn({ connectionId: "discord-byob-1", mode: "byob", displayName: "Custom Discord Bot", attachmentCapability: { inboundDirect: true, outboundDirect: true } }),
      linkedUsers: [],
    })),
    updateRouting: vi.fn(async ({ botBindings }) => ({
      connection: discordConn({ botBindings: botBindings ? [...botBindings] : [] }),
      linkedUsers: [],
    })),
    testPing: vi.fn(async () => ({
      ping: { ok: true, ready: true, status: "connected" as const, message: "Connected", latencyMs: 21 },
    })),
    reconnect: vi.fn(async () => ({ connection: discordConn(), linkedUsers: [] })),
    disconnect: vi.fn(async () => ({ connection: discordConn({ status: "disabled", enabled: false }), linkedUsers: [] })),
    removeConnection: vi.fn(async (_p, connectionId) => ({ connectionId })),
    issueLinkCode: vi.fn(async () => ({ code: "DISC-4422", expiresAt: "2026-12-12T12:00:00Z" })),
    unlinkUser: vi.fn(async () => ({ connection: discordConn(), linkedUsers: [] })),
    listScopes: vi.fn(async () => [{ id: "120000000000000001", name: "bot-ops", isPrivate: false, isMember: true, kind: "text" }]),
    ...overrides,
  };
}

describe("DiscordSettingsPage", () => {
  it("shows server identity, saved owner scope and upload limits before opening routing", async () => {
    setWebLocaleForTest("en");
    const host = await mount(createElement(DiscordSettingsPage, {
      port: makePort(),
      connections: [
        discordConn({ channelScope: "listed", allowedScopeIds: ["123", "456"] }),
        discordConn({ connectionId: "custom-bot", externalScopeId: "", mode: "byob",
          attachmentCapability: { inboundDirect: true, outboundDirect: true } }),
      ],
      onUpsertConnection: vi.fn(),
      onRemoveConnection: vi.fn(),
    }));
    const card = host.querySelector('[data-channel-connection="discord-srv-1"]');
    for (const value of ["GOAT Labs Server", "Server ID", "118293847561029384", "GOAT#0001", "Connection ID", "discord-srv-1", "1-Click OAuth"]) {
      expect(card?.textContent).toContain(value);
    }
    const tools = card?.querySelector("[data-channel-owner-tools]");
    expect(tools?.textContent).toContain("Owner only");
    expect(tools?.textContent).toContain("Listed channels only (2)");
    expect(tools?.querySelector("button, input")).toBeNull();
    expect(card?.textContent).toContain("active interaction");
    expect(card?.textContent).toContain("Tool uploads require a BYOB");
    const custom = host.querySelector('[data-channel-connection="custom-bot"]');
    expect(custom?.textContent).not.toContain("Server ID");
    expect(custom?.textContent).toContain("servers the bot has joined");
    expect(custom?.textContent).toContain("Direct inbound and outbound");
    expect(custom?.textContent).toContain("Tool uploads are limited to 10 MiB per file");
    expect(card?.textContent).not.toContain("10 MiB");
  });

  it("builds a least-privilege OAuth2 invite URL only for valid Discord snowflake application IDs", () => {
    const url = buildDiscordInviteUrl("123456789012345678");
    expect(url).toContain("client_id=123456789012345678");
    expect(url).toContain("permissions=274878008320");
    expect(url).toContain("scope=bot%20applications.commands");
    expect((274878008320n & (1n << 15n)) !== 0n).toBe(true);
    expect(buildDiscordInviteUrl("not-a-snowflake")).toBeNull();
  });

  it("runs 1-Click OAuth2 start, shows zero-egress capability note, and completes manual handoff", async () => {
    setWebLocaleForTest("en");
    const port = makePort();
    const onUpsert = vi.fn();
    const host = await mount(
      createElement(DiscordSettingsPage, {
        port,
        connections: [],
        onUpsertConnection: onUpsert,
        onRemoveConnection: vi.fn(),
      }),
    );

    expect(host.querySelector('[data-channel-capability="discord"]')?.textContent).toContain("BYOB Bot Token");
    expect(host.querySelector('[data-discord-servers-empty]')).not.toBeNull();

    await act(async () => host.querySelector<HTMLButtonElement>('[data-discord-connect-oauth]')?.click());
    expect(port.startOAuth).toHaveBeenCalledWith({
      platform: "discord",
      callbackOrigin: "http://localhost:3000",
      clientSurface: "web",
    });
    expect(host.querySelector('[data-channel-oauth-pending="discord"]')).not.toBeNull();

    const input = host.querySelector<HTMLInputElement>('[data-oauth-handoff-input]');
    expect(input).not.toBeNull();
    if (input) await act(async () => setInputValue(input, "handoff_abc_123"));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-oauth-handoff-submit]')?.click());

    expect(port.completeOAuth).toHaveBeenCalledWith({ platform: "discord", state: "st_disc_1", handoffCode: "handoff_abc_123" });
    expect(onUpsert).toHaveBeenCalledWith(expect.objectContaining({ connectionId: "discord-srv-2" }));
  });

  it("supports BYOB Bot Token verification, Application ID invite URL, ping, routing, link code, and 2-step remove", async () => {
    setWebLocaleForTest("en");
    const port = makePort();
    const onUpsert = vi.fn();
    const onRemove = vi.fn();
    const host = await mount(
      createElement(DiscordSettingsPage, {
        port,
        connections: [discordConn()],
        availableBots: [{ id: "main", name: "GOAT" }],
        onUpsertConnection: onUpsert,
        onRemoveConnection: onRemove,
      }),
    );

    // Ping & routing expansion + link code
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-action="ping"]')?.click());
    expect(host.querySelector('[data-channel-action-feedback]')?.textContent).toContain("21 ms");

    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-action="routing"]')?.click());
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-generate-link-code]')?.click());
    expect(host.querySelector('[data-channel-link-command]')?.textContent).toBe("/link DISC-4422");
    expect(host.querySelector('[data-discord-link-hint]')?.textContent).toContain("/link");
    expect(host.querySelector('[data-discord-link-hint]')?.textContent).toContain("BYOB");

    // 2-step remove confirmation
    const removeButtons = host.querySelectorAll<HTMLButtonElement>('button[aria-label="Remove"]');
    await act(async () => removeButtons[0]?.click());
    expect(host.querySelector('[data-channel-remove-confirm="discord-srv-1"]')).not.toBeNull();
    await act(async () => host.querySelector<HTMLButtonElement>('button[aria-label="Remove connection"]')?.click());
    expect(port.removeConnection).toHaveBeenCalledWith("discord", "discord-srv-1");
    expect(onRemove).toHaveBeenCalledWith("discord-srv-1");

    // Expand BYOB disclosure, enter App ID & Bot Token, Save & Verify
    await act(async () => host.querySelector<HTMLButtonElement>('[data-channel-disclosure-toggle="discord-byob"]')?.click());
    const appIdInput = host.querySelector<HTMLInputElement>('[data-discord-app-id]');
    if (appIdInput) await act(async () => setInputValue(appIdInput, "123456789012345678"));
    expect(host.querySelector('[data-discord-invite-box]')?.textContent).toContain("client_id=123456789012345678");

    const tokenInput = host.querySelector<HTMLInputElement>('[data-discord-byob-token]');
    if (tokenInput) await act(async () => setInputValue(tokenInput, "MTIzNDU2.fake.token"));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-discord-byob-save]')?.click());
    expect(port.configureByob).toHaveBeenCalledWith(
      expect.objectContaining({
        platform: "discord",
        enabled: true,
        credentials: { botToken: "MTIzNDU2.fake.token", clearCredentials: false },
      }),
    );
  });

  it("asks before it disconnects, one question at a time, and drops the question once the connection is off", async () => {
    setWebLocaleForTest("en");
    const port = makePort();
    const view = (connection: ChannelConnectionConfig) => createElement(DiscordSettingsPage, {
      port, connections: [connection], onUpsertConnection: vi.fn(), onRemoveConnection: vi.fn(),
    });
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => { act(() => root.unmount()); host.remove(); };
    const show = (connection: ChannelConnectionConfig) => act(async () => root.render(view(connection)));
    const click = (selector: string) => act(async () => host.querySelector<HTMLButtonElement>(selector)?.click());
    const bar = () => host.querySelector('[data-channel-disconnect-confirm="discord-srv-1"]');
    await show(discordConn());

    await click('[data-channel-action="disconnect"]');
    expect(bar()?.getAttribute("role")).toBe("alert");
    expect(bar()?.textContent).toContain("Disconnect GOAT Labs Server?");
    await click('button[aria-label="Remove"]');
    expect(bar()).toBeNull();
    expect(host.querySelector("[data-channel-remove-confirm]")).not.toBeNull();
    await click('[data-channel-action="disconnect"]');
    expect(host.querySelector("[data-channel-remove-confirm]")).toBeNull();
    await click("[data-channel-disconnect-confirm] button");
    expect(bar()).toBeNull();
    expect(document.activeElement?.getAttribute("data-channel-action"), "Cancel returns the focus").toBe("disconnect");
    expect(port.disconnect).not.toHaveBeenCalled();

    // Turned off on another device while the question is open: it does not come back with the connection.
    await click('[data-channel-action="disconnect"]');
    await show(discordConn({ enabled: false, status: "disabled" }));
    expect(bar()).toBeNull();
    await show(discordConn());
    expect(bar()).toBeNull();

    vi.mocked(port.disconnect).mockRejectedValueOnce(new Error("host busy"));
    await click('[data-channel-action="disconnect"]');
    await click("[data-channel-disconnect-confirm] [data-danger-button]");
    expect(host.querySelector("[data-channel-action-feedback]")?.textContent).toContain("host busy");
    expect(bar(), "a failed try can be repeated").not.toBeNull();
    await click("[data-channel-disconnect-confirm] [data-danger-button]");
    expect(port.disconnect).toHaveBeenCalledTimes(2);
    expect(port.disconnect).toHaveBeenLastCalledWith("discord", "discord-srv-1");
    expect(bar()).toBeNull();
  });

  it("asks before it unlinks a person; cancel and closing routing drop the question", async () => {
    setWebLocaleForTest("en");
    const port = makePort();
    const host = await mount(createElement(DiscordSettingsPage, {
      port, connections: [discordConn()], onUpsertConnection: vi.fn(), onRemoveConnection: vi.fn(),
    }));
    const click = (selector: string) => act(async () => host.querySelector<HTMLButtonElement>(selector)?.click());
    const bar = () => host.querySelector('[data-channel-unlink-confirm="998877"]');
    await click('[data-channel-action="routing"]');
    await click('[data-linked-channel-user="998877"] button');
    expect(bar()?.textContent).toContain("Unlink jun.dev?");
    await click("[data-channel-unlink-confirm] button");
    expect(bar()).toBeNull();
    expect(document.activeElement).toBe(host.querySelector('[data-linked-channel-user="998877"] button'));

    await click('[data-linked-channel-user="998877"] button');
    await click('[data-channel-action="routing"]');
    await click('[data-channel-action="routing"]');
    expect(host.querySelector('[data-linked-channel-user="998877"]')).not.toBeNull();
    expect(bar()).toBeNull();
    expect(port.unlinkUser).not.toHaveBeenCalled();

    await click('[data-linked-channel-user="998877"] button');
    await click("[data-channel-unlink-confirm] [data-danger-button]");
    expect(port.unlinkUser).toHaveBeenCalledExactlyOnceWith("discord", "discord-srv-1", "998877");
    expect(document.activeElement?.hasAttribute("data-channel-generate-link-code")).toBe(true);
    expect(host.querySelector('[data-linked-channel-user="998877"]')).toBeNull();
  });

  it("asks hosted web and other remote browsers for the manual handoff page, lets Desktop use the host loopback, keeps loopback origins (#5552)", async () => {
    expect(resolveWebOAuthCallbackOrigin("null")).toBeUndefined();
    expect(resolveWebOAuthCallbackOrigin("app://-")).toBeUndefined();
    expect(resolveWebOAuthCallbackOrigin("file://")).toBeUndefined();
    expect(resolveWebOAuthCallbackOrigin("goat2://app")).toBeUndefined();
    expect(resolveWebOAuthCallbackOrigin("goat2-dev://app")).toBeUndefined();
    expect(resolveWebOAuthCallbackOrigin("")).toBeUndefined();
    expect(resolveWebOAuthCallbackOrigin("not a url")).toBeUndefined();
    // A browser on another device cannot reach the host's loopback callback.
    expect(resolveWebOAuthCallbackOrigin("https://nightly.app.trygoat.ai")).toBe("manual");
    expect(resolveWebOAuthCallbackOrigin("https://app.trygoat.ai")).toBe("manual");
    expect(resolveWebOAuthCallbackOrigin("http://192.168.1.20:3773")).toBe("manual");
    expect(resolveWebOAuthCallbackOrigin("https://goat.example.ts.net")).toBe("manual");
    // Loopback pages run on the host's machine: their own origin, or the host's loopback when unusable.
    expect(resolveWebOAuthCallbackOrigin("http://127.0.0.1:80")).toBeUndefined();
    expect(resolveWebOAuthCallbackOrigin("https://127.0.0.1:3875")).toBeUndefined();
    // Other spellings of this machine use the host's loopback too, like the host's own rule.
    expect(resolveWebOAuthCallbackOrigin("http://127.0.0.2:3875")).toBeUndefined();
    expect(resolveWebOAuthCallbackOrigin("http://[::ffff:127.0.0.1]:3875")).toBeUndefined();
    expect(resolveWebOAuthCallbackOrigin("http://app.localhost:5173")).toBeUndefined();
    expect(resolveWebOAuthCallbackOrigin("http://localhost.:3875")).toBeUndefined();
    expect(resolveWebOAuthCallbackOrigin("http://127.0.0.1.example.com:3875")).toBe("manual");
    expect(resolveWebOAuthCallbackOrigin("http://127.0.0.1:3875")).toBe("http://127.0.0.1:3875");
    expect(resolveWebOAuthCallbackOrigin("http://localhost:3875")).toBe("http://localhost:3875");
    expect(resolveWebOAuthCallbackOrigin("http://[::1]:3875")).toBe("http://[::1]:3875");

    const origLocation = window.location;
    try {
      for (const [origin, expected] of [
        ["null", undefined],
        ["app://-", undefined],
        ["https://nightly.app.trygoat.ai", "manual"],
        ["http://127.0.0.1:3875", "http://127.0.0.1:3875"],
      ] as const) {
        Object.defineProperty(window, "location", {
          configurable: true,
          value: { origin },
        });
        const port = makePort();
        const host = await mount(
          createElement(DiscordSettingsPage, {
            port,
            connections: [],
            onUpsertConnection: vi.fn(),
            onRemoveConnection: vi.fn(),
          }),
        );
        await act(async () => host.querySelector<HTMLButtonElement>('[data-discord-connect-oauth]')?.click());
        expect(port.startOAuth).toHaveBeenCalledWith({
          platform: "discord",
          ...(expected ? { callbackOrigin: expected } : {}),
          clientSurface: "web",
        });
        cleanup?.();
        cleanup = null;
      }
    } finally {
      Object.defineProperty(window, "location", { configurable: true, value: origLocation });
    }
  });

  it("supports adding multiple BYOB Discord bots by omitting connectionId via Add another bot", async () => {
    setWebLocaleForTest("en");
    const port = makePort({
      configureByob: vi.fn(async (input) => ({
        connection: discordConn({
          connectionId: input.connectionId ?? "discord-byob-2",
          mode: "byob",
          displayName: "Second Discord Bot",
          botHandle: "SecondBot#0002",
        }),
        linkedUsers: [],
      })),
    });
    const onUpsert = vi.fn();
    const host = await mount(
      createElement(DiscordSettingsPage, {
        port,
        connections: [
          discordConn({ connectionId: "discord-byob-1", mode: "byob", displayName: "First Discord Bot" }),
        ],
        onUpsertConnection: onUpsert,
        onRemoveConnection: vi.fn(),
      }),
    );

    // Existing BYOB bot is listed; click "Add another bot" to omit connectionId
    expect(host.querySelector('[data-byob-connection-row="discord-byob-1"]')).not.toBeNull();
    await act(async () => host.querySelector<HTMLButtonElement>('[data-byob-add-another="discord"]')?.click());
    expect(host.querySelector('[data-discord-byob-mode]')?.getAttribute("data-discord-byob-mode")).toBe("add");

    const tokenInput = host.querySelector<HTMLInputElement>('[data-discord-byob-token]');
    if (tokenInput) await act(async () => setInputValue(tokenInput, "second_discord_bot_token_123456"));
    await act(async () => host.querySelector<HTMLButtonElement>('[data-discord-byob-save]')?.click());

    const callArg = (port.configureByob as ReturnType<typeof vi.fn>).mock.calls[0]?.[0];
    expect(callArg.platform).toBe("discord");
    expect(callArg.connectionId).toBeUndefined();
    expect(onUpsert).toHaveBeenCalledWith(expect.objectContaining({ connectionId: "discord-byob-2" }));
  });
});
